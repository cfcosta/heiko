//! Pure / narrow-port multi-repository pull request shipping, keep-pushing,
//! status polling, merge, and crash-recovery coordinator (ADR 0023, ADR 0077).
//!
//! Parameterized over [`ShippingPort`], [`ShipVcs`], and [`Forge`] so
//! production [`super::Host`] and fast in-memory property models execute the
//! exact same transition and recovery logic without `&Host`, real SQLite, or
//! real `jj-lib`.

use std::{collections::BTreeMap, sync::Arc};

use heiko_agent::tool::RunId;
use heiko_ui_plugin::{
    forge::{
        Checks as ForgeChecks,
        Forge,
        MergeMethod,
        OpenPull,
        Opened,
        PullState,
        ReviewDecision,
    },
    points::IssuePr,
    registry::HostFuture,
    vcs::{After, MissingReplayBase, Newest, Remote, ShipVcs},
};
use serde::{Deserialize, Serialize};

use crate::pull_request::{
    Checks,
    LocalBookmark,
    PrCommit,
    PrDraftEdit,
    PrState,
    PullRequest,
    RepoPullRequest,
    Review,
    Revisions,
};

/// Snapshot of `(repo_name -> run_head commit_id)` taken when a PR draft is
/// prepared, used to reject stale drafts before shipping (issue #37).
pub type DraftSnapshot = BTreeMap<String, Option<String>>;

/// A pull request opened from a run, tracked for follow-up pushes, status
/// polling, and merging.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenPr {
    pub repo_name: String,
    pub forge_repo: String,
    pub branch: String,
    pub base: String,
    pub title: String,
    pub body: String,
    pub summary: String,
    pub tests: Option<String>,
    pub commits: Vec<PrCommit>,
    pub draft: bool,
    pub keep_pushing: bool,
    pub number: u64,
    pub url: String,
    /// The branch's commit SHA on the forge, and the jj change id of the
    /// run's last commit in it.
    pub head: String,
    pub change: String,
    /// Source `commit_id`s (oldest first) already published to this PR up to
    /// and including `change` (issue #18).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub published_commits: Vec<String>,
    /// Last follow-up push error for this repository, if any (issues #3, #33).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push_error: Option<String>,
    pub state: PrState,
    /// The run's commit the tests in the description passed on (ADR 0082).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tests_on: Option<String>,
    /// The branch head the forge last reported checks for (ADR 0082).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks_on: Option<String>,
}

impl OpenPr {
    /// The revisions this pull request is bound to (ADR 0082): the last
    /// of the run's commits pushed, the branch head, and what its tests
    /// and checks ran on.
    pub fn revisions(&self) -> Revisions {
        Revisions {
            revision: self.published_commits.last().cloned(),
            pushed: (!self.head.is_empty()).then(|| self.head.clone()),
            tests_on: self.tests_on.clone(),
            checks_on: self.checks_on.clone(),
        }
    }
}

/// Per-repository shipping state persisted during a multi-repo ship so
/// interrupted pushes or PR creations resume without duplicates (issue #1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RepoShipState {
    Pending,
    Pushed {
        head: String,
        change: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        published_commits: Vec<String>,
    },
    Opened(Box<OpenPr>),
}

/// Persisted per-repository shipping progress entry (issue #1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoShipProgress {
    pub repo_name: String,
    pub forge_repo: String,
    pub branch: String,
    pub base: String,
    pub title: String,
    pub body: String,
    pub summary: String,
    pub tests: Option<String>,
    pub commits: Vec<PrCommit>,
    pub draft: bool,
    pub keep_pushing: bool,
    pub state: RepoShipState,
    /// The run's commit the draft was written on, which its tests passed
    /// on (ADR 0082).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tests_on: Option<String>,
}

impl RepoShipProgress {
    pub fn to_repo_pull_request(&self) -> RepoPullRequest {
        match &self.state {
            RepoShipState::Opened(pr) => RepoPullRequest {
                repo: pr.forge_repo.clone(),
                repo_name: pr.repo_name.clone(),
                head: pr.branch.clone(),
                base: pr.base.clone(),
                mergeable: true,
                summary: pr.summary.clone(),
                tests: pr.tests.clone(),
                title: pr.title.clone(),
                body: pr.body.clone(),
                commits: pr.commits.clone(),
                draft: pr.draft,
                push_error: pr.push_error.clone(),
                state: pr.state.clone(),
                revisions: pr.revisions(),
            },
            RepoShipState::Pending | RepoShipState::Pushed { .. } => {
                RepoPullRequest {
                    repo: self.forge_repo.clone(),
                    repo_name: self.repo_name.clone(),
                    head: self.branch.clone(),
                    base: self.base.clone(),
                    mergeable: true,
                    summary: self.summary.clone(),
                    tests: self.tests.clone(),
                    title: self.title.clone(),
                    body: self.body.clone(),
                    commits: self.commits.clone(),
                    draft: self.draft,
                    push_error: None,
                    state: PrState::Draft,
                    revisions: Revisions {
                        revision: self.tests_on.clone(),
                        tests_on: self.tests_on.clone(),
                        ..Revisions::default()
                    },
                }
            }
        }
    }
}

/// Durable record of a run's shipped pull requests, local `ship/*` bookmarks,
/// and in-flight multi-repo shipping progress (ADR 0077, issue #1).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShippedRecord {
    pub prs: Vec<OpenPr>,
    #[serde(default)]
    pub local_bookmarks: Vec<LocalBookmark>,
    #[serde(default)]
    pub merged: bool,
    /// Per-repo progress while a multi-repo ship is in flight or
    /// interrupted before all PRs are opened (issue #1).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub progress: Vec<RepoShipProgress>,
}

impl ShippedRecord {
    /// Builds a partial [`ShippedRecord`] snapshot from in-flight per-repo
    /// shipping progress.
    pub fn from_progress(
        progress: &[RepoShipProgress],
        local_bookmarks: &[LocalBookmark],
    ) -> Self {
        let opened_so_far: Vec<OpenPr> = progress
            .iter()
            .filter_map(|p| match &p.state {
                RepoShipState::Opened(pr) => Some((**pr).clone()),
                _ => None,
            })
            .collect();
        Self {
            prs: opened_so_far,
            local_bookmarks: local_bookmarks.to_vec(),
            merged: false,
            progress: progress.to_vec(),
        }
    }

    pub fn to_pull_request(&self) -> Option<PullRequest> {
        if !self.progress.is_empty() && self.prs.len() < self.progress.len() {
            let (first, rest) = self.progress.split_first()?;
            let first_view = first.to_repo_pull_request();
            return Some(PullRequest {
                repo: first_view.repo,
                repo_name: first_view.repo_name,
                head: first_view.head,
                base: first_view.base,
                mergeable: first_view.mergeable,
                summary: first_view.summary,
                tests: first_view.tests,
                title: first_view.title,
                body: first_view.body,
                commits: first_view.commits,
                draft: first_view.draft,
                keep_pushing: first.keep_pushing,
                push_error: first_view.push_error,
                state: first_view.state,
                revisions: first_view.revisions,
                siblings: rest
                    .iter()
                    .map(RepoShipProgress::to_repo_pull_request)
                    .collect(),
                local_bookmarks: self.local_bookmarks.clone(),
            });
        }
        if let Some((first, rest)) = self.prs.split_first() {
            let state_of = |pr: &OpenPr| {
                if self.merged {
                    PrState::Merged {
                        number: pr.number,
                        url: pr.url.clone(),
                    }
                } else {
                    pr.state.clone()
                }
            };
            let first_state = state_of(first);
            let first_merged = matches!(first_state, PrState::Merged { .. });
            Some(PullRequest {
                repo: first.forge_repo.clone(),
                repo_name: first.repo_name.clone(),
                head: first.branch.clone(),
                base: first.base.clone(),
                mergeable: true,
                summary: first.summary.clone(),
                tests: first.tests.clone(),
                title: first.title.clone(),
                body: first.body.clone(),
                commits: first.commits.clone(),
                draft: !first_merged && first.draft,
                keep_pushing: first.keep_pushing,
                push_error: if first_merged {
                    None
                } else {
                    first.push_error.clone()
                },
                state: first_state,
                revisions: first.revisions(),
                siblings: rest
                    .iter()
                    .map(|pr| {
                        let st = state_of(pr);
                        let is_m = matches!(st, PrState::Merged { .. });
                        RepoPullRequest {
                            repo: pr.forge_repo.clone(),
                            repo_name: pr.repo_name.clone(),
                            head: pr.branch.clone(),
                            base: pr.base.clone(),
                            mergeable: true,
                            summary: pr.summary.clone(),
                            tests: pr.tests.clone(),
                            title: pr.title.clone(),
                            body: pr.body.clone(),
                            commits: pr.commits.clone(),
                            draft: !is_m && pr.draft,
                            push_error: if is_m {
                                None
                            } else {
                                pr.push_error.clone()
                            },
                            state: st,
                            revisions: pr.revisions(),
                        }
                    })
                    .collect(),
                local_bookmarks: self.local_bookmarks.clone(),
            })
        } else if !self.local_bookmarks.is_empty() {
            let first = &self.local_bookmarks[0];
            Some(PullRequest {
                repo: String::new(),
                repo_name: first.repo.clone(),
                head: first.bookmark.clone(),
                base: "local".into(),
                mergeable: true,
                title: format!("Ship {}", first.bookmark),
                state: if self.merged {
                    PrState::Merged {
                        number: 0,
                        url: String::new(),
                    }
                } else {
                    PrState::Draft
                },
                local_bookmarks: self.local_bookmarks.clone(),
                ..PullRequest::default()
            })
        } else {
            None
        }
    }

    pub fn to_issue_prs(&self) -> Vec<IssuePr> {
        self.prs
            .iter()
            .map(|pr| {
                let (state, checks, review) = if self.merged {
                    ("merged", "passed", "approved")
                } else {
                    match &pr.state {
                        PrState::Opened { checks, review, .. } => (
                            if pr.draft { "draft" } else { "open" },
                            checks.as_issue_str(),
                            review.as_issue_str(),
                        ),
                        PrState::Merging { .. } => {
                            ("open", "passed", "approved")
                        }
                        PrState::Merged { .. } => {
                            ("merged", "passed", "approved")
                        }
                        PrState::Closed { .. } => ("closed", "none", "none"),
                        PrState::Draft
                        | PrState::Creating
                        | PrState::Failed(_) => ("open", "none", "none"),
                    }
                };
                IssuePr {
                    repo: pr.forge_repo.clone(),
                    number: pr.number,
                    url: pr.url.clone(),
                    state: state.to_owned(),
                    checks: checks.to_owned(),
                    review: review.to_owned(),
                }
            })
            .collect()
    }
}

/// How a persisted [`ShippedRecord`] restores into in-memory shipping state
/// after a restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoredShipping {
    Merged,
    InProgress {
        draft: Box<PullRequest>,
        progress: Vec<RepoShipProgress>,
        local_bookmarks: Vec<LocalBookmark>,
    },
    Open(Vec<OpenPr>),
    None,
}

/// Pure restart recovery classification for a persisted [`ShippedRecord`].
pub fn restore_from_record(record: &ShippedRecord) -> RestoredShipping {
    if record.merged {
        return RestoredShipping::Merged;
    }
    if !record.progress.is_empty() && record.prs.len() < record.progress.len() {
        if let Some(draft) = record.to_pull_request() {
            return RestoredShipping::InProgress {
                draft: Box::new(draft),
                progress: record.progress.clone(),
                local_bookmarks: record.local_bookmarks.clone(),
            };
        }
    } else if !record.prs.is_empty() {
        return RestoredShipping::Open(record.prs.clone());
    }
    RestoredShipping::None
}

pub fn map_checks(checks: ForgeChecks) -> Checks {
    match checks {
        ForgeChecks::Running => Checks::Running,
        ForgeChecks::Passed => Checks::Passed,
        ForgeChecks::Failed => Checks::Failed,
        ForgeChecks::None => Checks::None,
    }
}

pub fn map_review(review: ReviewDecision) -> Review {
    match review {
        ReviewDecision::None => Review::None,
        ReviewDecision::Pending => Review::Pending,
        ReviewDecision::Approved => Review::Approved,
        ReviewDecision::ChangesRequested => Review::ChangesRequested,
    }
}

pub fn sanitize_branch_tail(raw: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '.' || ch == '_' {
            out.push(ch.to_ascii_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() { "work".into() } else { out }
}

/// Allocates a unique `ship/<tail>` bookmark name that does not collide with
/// any existing local bookmark in `existing` (issue #5).
pub fn allocate_local_bookmark(tail: &str, existing: &[String]) -> String {
    let base = format!("ship/{tail}");
    if !existing.iter().any(|name| name == &base) {
        return base;
    }
    let mut suffix = 2u32;
    loop {
        let candidate = format!("ship/{tail}-{suffix}");
        if !existing.iter().any(|name| name == &candidate) {
            return candidate;
        }
        suffix += 1;
    }
}

/// Whether Git's answer is the forge refusing the push: an HTTP 403.
pub fn is_push_refused(error: &anyhow::Error) -> bool {
    format!("{error:#}").contains("The requested URL returned error: 403")
}

/// Builds the initial `Pending` per-repository shipping progress list from a
/// prepared [`PullRequest`] draft and any user title/body/sibling edits.
pub fn build_initial_progress(
    draft: &PullRequest,
    title: &str,
    body: &str,
    as_draft: bool,
    keep_pushing: bool,
    sibling_edits: &[PrDraftEdit],
) -> Vec<RepoShipProgress> {
    let mut targets: Vec<RepoPullRequest> = Vec::new();
    if !draft.repo.is_empty() {
        targets.push(RepoPullRequest {
            repo: draft.repo.clone(),
            repo_name: draft.repo_name.clone(),
            head: draft.head.clone(),
            base: draft.base.clone(),
            mergeable: draft.mergeable,
            summary: draft.summary.clone(),
            tests: draft.tests.clone(),
            title: if title.trim().is_empty() {
                draft.title.clone()
            } else {
                title.to_owned()
            },
            body: body.to_owned(),
            commits: draft.commits.clone(),
            draft: as_draft,
            push_error: None,
            state: PrState::Creating,
            revisions: draft.revisions.clone(),
        });
    }
    for sib in &draft.siblings {
        let mut next = sib.clone();
        if let Some(edit) = sibling_edits.iter().find(|e| e.repo == sib.repo) {
            if !edit.title.trim().is_empty() {
                next.title = edit.title.clone();
            }
            next.body = edit.body.clone();
        }
        next.draft = as_draft;
        targets.push(next);
    }

    targets
        .into_iter()
        .map(|target| RepoShipProgress {
            repo_name: target.repo_name,
            forge_repo: target.repo,
            branch: target.head,
            base: target.base,
            title: target.title,
            body: target.body,
            summary: target.summary,
            tests: target.tests,
            commits: target.commits,
            draft: as_draft,
            keep_pushing,
            state: RepoShipState::Pending,
            tests_on: target.revisions.tests_on,
        })
        .collect()
}

/// Resolved repository entry passed through [`ShippingPort`].
#[derive(Clone)]
pub struct ShipRepoHandle {
    pub repo_name: String,
    pub forge_repo: Option<String>,
    pub vcs: Arc<dyn ShipVcs>,
}

/// Narrow host port required by [`ShippingCoordinator`] for multi-repo PR
/// shipping, keep-pushing, status polling, and merge finalization.
pub trait ShippingPort: Send + Sync {
    /// Whether `run` currently has an active turn running.
    fn is_running(&self, run: &RunId) -> bool;

    /// Mounted repositories for `run` (home repo first).
    fn mounted_repos<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Vec<ShipRepoHandle>>>;

    /// Resolves a forge-backed repository by `repo_name` or `forge_repo`.
    fn resolve_repo<'a>(
        &'a self,
        run: &'a RunId,
        repo_name: &'a str,
        forge_repo: &'a str,
    ) -> HostFuture<'a, anyhow::Result<ShipRepoHandle>>;

    /// Resolves a local repository by `repo_name`, if mounted.
    fn local_repo<'a>(
        &'a self,
        repo_name: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Option<Arc<dyn ShipVcs>>>>;

    /// Workspace name for `run`, if any.
    fn workspace_of<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, Option<String>>;

    /// Whether `workspace` exists on disk for `vcs`.
    fn workspace_exists(&self, vcs: &dyn ShipVcs, workspace: &str) -> bool {
        vcs.workspace_dir(workspace).exists()
    }

    /// Active forge plugin, if configured.
    fn forge(&self) -> Option<Arc<dyn Forge>>;

    /// Remote URL + credentials for pushing `repo_name`.
    fn forge_remote<'a>(
        &'a self,
        repo_name: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Remote>>;

    /// Fetches upstream for `repo_name` (used on keep-pushing retry and after
    /// merge finalization).
    fn update_repo<'a>(
        &'a self,
        repo_name: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>>;

    /// Persists intermediate per-repo shipping progress (in-memory state +
    /// durable store + UI updates) after each push and each PR open.
    fn persist_ship_progress<'a>(
        &'a self,
        run: &'a RunId,
        record: &'a ShippedRecord,
        draft_view: PullRequest,
        snapshot: DraftSnapshot,
        progress: Vec<RepoShipProgress>,
        local_bookmarks: Vec<LocalBookmark>,
    ) -> HostFuture<'a, anyhow::Result<()>>;

    /// Persists an updated open/partial-merge [`ShippedRecord`] (in-memory
    /// state + durable store + UI updates).
    fn persist_open_record<'a>(
        &'a self,
        run: &'a RunId,
        record: &'a ShippedRecord,
        wake_watcher: bool,
        notify_stage: Option<&'a str>,
    ) -> HostFuture<'a, anyhow::Result<()>>;

    /// Persists a finalized merged [`ShippedRecord`] (including local-only
    /// shipping completion).
    fn persist_finalized_record<'a>(
        &'a self,
        run: &'a RunId,
        record: &'a ShippedRecord,
        prs_count: usize,
        touched_repos: Vec<String>,
    ) -> HostFuture<'a, anyhow::Result<()>>;
}

/// Inputs to [`ShippingCoordinator::ship_pull_requests`].
pub struct ShipRequest<'a> {
    pub draft: &'a PullRequest,
    pub title: &'a str,
    pub body: &'a str,
    pub as_draft: bool,
    pub keep_pushing: bool,
    pub reviewers: &'a [String],
    pub sibling_edits: &'a [PrDraftEdit],
}

/// Pre-existing shipping state passed into
/// [`ShippingCoordinator::ship_pull_requests`].
pub struct ShipResumeState {
    pub resuming: bool,
    pub progress: Vec<RepoShipProgress>,
    pub local_bookmarks: Vec<LocalBookmark>,
    pub saved_snapshot: DraftSnapshot,
}

/// Result of [`ShippingCoordinator::ship_pull_requests`].
#[derive(Debug, Clone)]
pub enum ShipOutcome {
    LocalOnly {
        record: ShippedRecord,
        touched_repos: Vec<String>,
    },
    Opened {
        record: ShippedRecord,
        first_opened: Option<(Opened, String)>,
        touched_repos: Vec<String>,
    },
}

/// Result of [`ShippingCoordinator::push_later_commits`].
#[derive(Debug, Clone)]
pub struct PushLaterOutcome {
    pub open_list: Vec<OpenPr>,
    pub local_bookmarks: Vec<LocalBookmark>,
    pub any_pushed: bool,
    pub errors: Vec<(String, String)>,
}

/// Result of [`ShippingCoordinator::poll_pull_requests`].
#[derive(Debug, Clone)]
pub struct PollOutcome {
    pub open_list: Vec<OpenPr>,
    pub changed: bool,
    pub all_merged: bool,
}

/// Result of [`ShippingCoordinator::merge_pull_requests`].
#[derive(Debug, Clone)]
pub struct MergeOutcome {
    pub open_list: Vec<OpenPr>,
    pub all_merged: bool,
}

/// Result of [`ShippingCoordinator::finalize_merged_run`].
#[derive(Debug, Clone)]
pub enum FinalizeOutcome {
    DeferredUnshipped(ShippedRecord),
    Finalized {
        record: ShippedRecord,
        prs_count: usize,
    },
}

fn no_forge_err() -> anyhow::Error {
    anyhow::anyhow!(
        "No forge plugin is configured; enable a forge plugin to ship pull requests"
    )
}

/// Production decision & crash-recovery coordinator for multi-repo PR
/// shipping, keep-pushing, polling, and merge finalization.
pub struct ShippingCoordinator<'a> {
    port: &'a dyn ShippingPort,
}

impl<'a> ShippingCoordinator<'a> {
    pub fn new(port: &'a dyn ShippingPort) -> Self {
        Self { port }
    }

    async fn checkpoint_ship_progress(
        &self,
        run: &RunId,
        draft: &PullRequest,
        saved_snapshot: &DraftSnapshot,
        progress: &[RepoShipProgress],
        local_bookmarks: &[LocalBookmark],
    ) -> anyhow::Result<()> {
        let partial = ShippedRecord::from_progress(progress, local_bookmarks);
        let draft_view =
            partial.to_pull_request().unwrap_or_else(|| draft.clone());
        self.port
            .persist_ship_progress(
                run,
                &partial,
                draft_view,
                saved_snapshot.clone(),
                progress.to_vec(),
                local_bookmarks.to_vec(),
            )
            .await
    }

    async fn explain_push(
        &self,
        error: anyhow::Error,
        full_name: &str,
    ) -> anyhow::Error {
        match self.port.forge() {
            Some(forge) if is_push_refused(&error) => {
                anyhow::anyhow!(forge.push_refused(full_name).await)
            }
            _ => error,
        }
    }

    /// Captures `(repo_name -> run_head commit_id)` for every mounted
    /// repository of `run` so [`Self::ship_pull_requests`] can detect stale
    /// drafts (issue #37).
    pub async fn capture_draft_snapshot(
        &self,
        run: &RunId,
    ) -> anyhow::Result<DraftSnapshot> {
        let mounted = self.port.mounted_repos(run).await?;
        let mut snapshot = DraftSnapshot::new();
        for repo in mounted {
            let head = repo.vcs.run_head(run).await?;
            snapshot.insert(repo.repo_name, head);
        }
        Ok(snapshot)
    }

    /// Checks whether `run` has any local work not yet represented on the
    /// remote PRs or local bookmarks (issue #4).
    pub async fn unshipped_work(
        &self,
        run: &RunId,
        open_list: &[OpenPr],
        local_bookmarks: &[LocalBookmark],
    ) -> anyhow::Result<Option<String>> {
        if self.port.is_running(run) {
            return Ok(Some(format!("{} is still running", run.0)));
        }
        let mounted = self.port.mounted_repos(run).await?;
        let workspace = self.port.workspace_of(run).await;

        for repo in mounted {
            // 1. Uncommitted edits in this repo's run workspace.
            if let Some(ws) = &workspace
                && self.port.workspace_exists(repo.vcs.as_ref(), ws)
                && matches!(
                    repo.vcs.newest(run, ws).await?,
                    Newest::Uncommitted
                )
            {
                return Ok(Some(format!(
                    "{} has uncommitted local edits",
                    repo.repo_name
                )));
            }

            let stack = repo.vcs.run_stack(run).await?;
            if stack.is_empty() {
                continue;
            }

            if let Some(pr) = open_list.iter().find(|p| {
                p.repo_name == repo.repo_name
                    || repo
                        .forge_repo
                        .as_deref()
                        .is_some_and(|f| f == p.forge_repo)
            }) {
                // 2. PR repo: check commits beyond `open.change` or rewritten
                //    published commits.
                if !pr.published_commits.is_empty() {
                    let current: Vec<&str> =
                        stack.iter().map(|c| c.commit_id.as_str()).collect();
                    let expected: Vec<&str> = pr
                        .published_commits
                        .iter()
                        .map(String::as_str)
                        .collect();
                    if current != expected {
                        if current.len() > expected.len()
                            && current[..expected.len()] == expected[..]
                        {
                            return Ok(Some(format!(
                                "{} has {} unpushed commit(s) beyond its PR",
                                repo.repo_name,
                                current.len() - expected.len()
                            )));
                        }
                        return Ok(Some(format!(
                            "{} has local commit changes that differ from \
                             its published PR",
                            repo.repo_name
                        )));
                    }
                } else if stack.last().map(|c| c.change_id.as_str())
                    != Some(pr.change.as_str())
                {
                    return Ok(Some(format!(
                        "{} has unpushed commits beyond its PR",
                        repo.repo_name
                    )));
                }
            } else if let Some(local) =
                local_bookmarks.iter().find(|b| b.repo == repo.repo_name)
            {
                // 3. Local-only repo with a ship/* bookmark: check if head
                //    advanced past the bookmarked commit.
                if let Some(expected_target) = &local.target {
                    let tip = stack.last().map(|c| c.commit_id.as_str());
                    if tip != Some(expected_target.as_str()) {
                        return Ok(Some(format!(
                            "{} has unshipped commits beyond {}",
                            repo.repo_name, local.bookmark
                        )));
                    }
                }
            } else {
                // 4. Repo has commits but was never included in any PR or
                //    local bookmark.
                return Ok(Some(format!(
                    "{} has local commits that were never shipped",
                    repo.repo_name
                )));
            }
        }
        Ok(None)
    }

    /// Executes or resumes multi-repository shipping (ADR 0077, issues #1, #5,
    /// #6, #18, #37, #48, #50).
    pub async fn ship_pull_requests(
        &self,
        run: &RunId,
        req: ShipRequest<'_>,
        resume: ShipResumeState,
    ) -> anyhow::Result<ShipOutcome> {
        struct ReadyPush {
            vcs: Arc<dyn ShipVcs>,
            remote: Remote,
            copy: String,
            change: String,
            published_commits: Vec<String>,
        }

        let mut progress = resume.progress;
        let mut local_bookmarks = resume.local_bookmarks;
        let saved_snapshot = resume.saved_snapshot;

        if !resume.resuming {
            // Issue #37: revalidate run & touched-repo set before any writes.
            if self.port.is_running(run) {
                anyhow::bail!(
                    "{} is still running; wait for its turn to finish before \
                     shipping",
                    run.0
                );
            }
            if !saved_snapshot.is_empty() {
                let current_snapshot = self.capture_draft_snapshot(run).await?;
                if current_snapshot != saved_snapshot {
                    anyhow::bail!(
                        "The run changed since this pull request draft was \
                         prepared; re-prepare the draft so all commits and \
                         repositories are up to date before shipping"
                    );
                }
            }

            progress = build_initial_progress(
                req.draft,
                req.title,
                req.body,
                req.as_draft,
                req.keep_pushing,
                req.sibling_edits,
            );
        }

        // Phase 1: fetch upstream, verify base branch exists, and replay every
        // still-Pending forge repo BEFORE pushing any branch (issues #6, #48).
        let mut ready_pushes: Vec<Option<ReadyPush>> =
            (0..progress.len()).map(|_| None).collect();
        for (idx, item) in progress.iter_mut().enumerate() {
            if !matches!(item.state, RepoShipState::Pending) {
                continue;
            }
            let handle = self
                .port
                .resolve_repo(run, &item.repo_name, &item.forge_repo)
                .await?;
            item.repo_name = handle.repo_name.clone();
            let remote = self.port.forge_remote(&handle.repo_name).await?;
            handle.vcs.update(remote.clone()).await.map_err(|error| {
                anyhow::anyhow!(
                    "Could not fetch upstream for {} ({}): {error:#}",
                    handle.repo_name,
                    item.forge_repo
                )
            })?;
            if !handle.vcs.has_upstream().await? {
                anyhow::bail!(
                    "Cannot open a pull request for {} ({}): remote base \
                     branch `{}` does not exist on the remote. Initialize \
                     `{}` on the remote first, then retry shipping.",
                    handle.repo_name,
                    item.forge_repo,
                    item.base,
                    item.base
                );
            }
            let replayed = handle.vcs.replay_run(run, None).await?;
            let last = replayed.commits.last();
            let copy =
                last.map(|commit| commit.copy.clone()).unwrap_or_default();
            let change = last
                .map(|commit| commit.change.change_id.clone())
                .unwrap_or_default();
            let published_commits = replayed
                .commits
                .iter()
                .map(|commit| commit.change.commit_id.clone())
                .collect();
            ready_pushes[idx] = Some(ReadyPush {
                vcs: handle.vcs,
                remote,
                copy,
                change,
                published_commits,
            });
        }

        // Phase 2: apply local bookmarks for local-only repos (never main!),
        // guarded by CAS so we never overwrite another run's bookmark (#5).
        let mut touched_repo_names: Vec<String> = Vec::new();
        for local in &mut local_bookmarks {
            if let Some(vcs) = self.port.local_repo(&local.repo).await? {
                if let Some(commit_hex) = vcs
                    .keep_local_bookmark_cas(
                        run,
                        &local.bookmark,
                        local.target.as_deref(),
                    )
                    .await?
                {
                    local.target = Some(commit_hex);
                }
                touched_repo_names.push(local.repo.clone());
            }
        }

        if progress.is_empty() {
            // Local-only shipping: record as completed.
            let record = ShippedRecord {
                prs: Vec::new(),
                local_bookmarks,
                merged: true,
                progress: Vec::new(),
            };
            self.port
                .persist_finalized_record(
                    run,
                    &record,
                    record.local_bookmarks.len(),
                    touched_repo_names.clone(),
                )
                .await?;
            return Ok(ShipOutcome::LocalOnly {
                record,
                touched_repos: touched_repo_names,
            });
        }

        // Phase 3: resumable per-repo push and PR creation (issue #1).
        let forge = self.port.forge().ok_or_else(no_forge_err)?;

        for idx in 0..progress.len() {
            // Step 3a: push branch if still Pending.
            if matches!(progress[idx].state, RepoShipState::Pending) {
                let ready =
                    ready_pushes[idx].take().expect("preflighted Pending item");
                let head = match ready
                    .vcs
                    .push_branch(
                        ready.remote,
                        progress[idx].branch.clone(),
                        None,
                        ready.copy,
                    )
                    .await
                {
                    Ok(head) => head,
                    Err(error) => {
                        return Err(self
                            .explain_push(error, &progress[idx].forge_repo)
                            .await);
                    }
                };
                progress[idx].state = RepoShipState::Pushed {
                    head,
                    change: ready.change,
                    published_commits: ready.published_commits,
                };
                self.checkpoint_ship_progress(
                    run,
                    req.draft,
                    &saved_snapshot,
                    &progress,
                    &local_bookmarks,
                )
                .await?;
            }

            // Step 3b: open pull request if Pushed.
            if let RepoShipState::Pushed {
                head,
                change,
                published_commits,
            } = progress[idx].state.clone()
            {
                let item = &progress[idx];
                let opened = forge
                    .open_pull(OpenPull {
                        repo: item.forge_repo.clone(),
                        title: item.title.clone(),
                        body: item.body.clone(),
                        head: item.branch.clone(),
                        base: item.base.clone(),
                        draft: item.draft,
                        reviewers: req.reviewers.to_vec(),
                    })
                    .await?;
                let open_pr = OpenPr {
                    repo_name: item.repo_name.clone(),
                    forge_repo: item.forge_repo.clone(),
                    branch: item.branch.clone(),
                    base: item.base.clone(),
                    title: item.title.clone(),
                    body: item.body.clone(),
                    summary: item.summary.clone(),
                    tests: item.tests.clone(),
                    commits: item.commits.clone(),
                    draft: item.draft,
                    keep_pushing: item.keep_pushing,
                    number: opened.number,
                    url: opened.url.clone(),
                    head,
                    change,
                    published_commits,
                    push_error: None,
                    tests_on: item.tests_on.clone(),
                    checks_on: None,
                    state: PrState::Opened {
                        number: opened.number,
                        url: opened.url,
                        checks: Checks::Running,
                        review: if req.reviewers.is_empty() {
                            Review::None
                        } else {
                            Review::Pending
                        },
                        mergeable: true,
                    },
                };
                progress[idx].state = RepoShipState::Opened(Box::new(open_pr));
                self.checkpoint_ship_progress(
                    run,
                    req.draft,
                    &saved_snapshot,
                    &progress,
                    &local_bookmarks,
                )
                .await?;
            }
        }

        let mut opened_prs: Vec<OpenPr> = progress
            .into_iter()
            .filter_map(|p| match p.state {
                RepoShipState::Opened(pr) => Some(*pr),
                _ => None,
            })
            .collect();
        for pr in &opened_prs {
            touched_repo_names.push(pr.repo_name.clone());
        }
        let first_opened = opened_prs.first().map(|pr| {
            (
                Opened {
                    number: pr.number,
                    url: pr.url.clone(),
                },
                pr.head.clone(),
            )
        });

        // Phase 4: cross-link sibling PRs when 2+ PRs were opened together.
        if opened_prs.len() >= 2 {
            let links: Vec<(String, u64, String)> = opened_prs
                .iter()
                .map(|pr| (pr.forge_repo.clone(), pr.number, pr.url.clone()))
                .collect();
            for pr in &mut opened_prs {
                let others: Vec<String> = links
                    .iter()
                    .filter(|(repo, num, _)| {
                        *repo != pr.forge_repo || *num != pr.number
                    })
                    .map(|(repo, num, url)| format!("- {repo}#{num} ({url})"))
                    .collect();
                if !others.is_empty() {
                    let cross = format!(
                        "{}\n\n### Related pull requests\n{}",
                        pr.body.trim_end(),
                        others.join("\n")
                    );
                    if forge
                        .update_pull_body(&pr.forge_repo, pr.number, &cross)
                        .await
                        .is_ok()
                    {
                        pr.body = cross;
                    }
                }
            }
        }

        let record = ShippedRecord {
            prs: opened_prs,
            local_bookmarks,
            merged: false,
            progress: Vec::new(),
        };
        Ok(ShipOutcome::Opened {
            record,
            first_opened,
            touched_repos: touched_repo_names,
        })
    }

    /// Pushes later commits across every live tracked repository where
    /// `keep_pushing` is enabled, persisting each repo immediately so sibling
    /// pushes are never lost on partial failure (issues #3, #18, #33, #50).
    pub async fn push_later_commits(
        &self,
        run: &RunId,
        mut open_list: Vec<OpenPr>,
        mut local_bookmarks: Vec<LocalBookmark>,
    ) -> anyhow::Result<PushLaterOutcome> {
        let mut any_pushed = false;
        let mut errors: Vec<(String, String)> = Vec::new();

        for idx in 0..open_list.len() {
            if !open_list[idx].keep_pushing || !open_list[idx].state.is_live() {
                continue;
            }
            let repo_name = open_list[idx].repo_name.clone();
            let forge_repo = open_list[idx].forge_repo.clone();
            let branch = open_list[idx].branch.clone();
            let expected_head = open_list[idx].head.clone();
            let after = After {
                head: open_list[idx].head.clone(),
                change_id: open_list[idx].change.clone(),
                published_commits: open_list[idx].published_commits.clone(),
            };

            let step_result: anyhow::Result<
                Option<(String, String, Vec<String>)>,
            > = async {
                let handle = self
                    .port
                    .resolve_repo(run, &repo_name, &forge_repo)
                    .await?;
                let remote = self.port.forge_remote(&handle.repo_name).await?;
                let replayed =
                    match handle.vcs.replay_run(run, Some(after.clone())).await
                    {
                        Ok(replayed) => replayed,
                        Err(err)
                            if err
                                .downcast_ref::<MissingReplayBase>()
                                .is_some() =>
                        {
                            // An external commit on the PR branch is not in
                            // the local checkout yet; fetch once and retry.
                            if let Err(fetch_err) =
                                self.port.update_repo(&handle.repo_name).await
                            {
                                return Err(err.context(format!(
                                    "Could not fetch repository `{}` to resolve missing PR base: {fetch_err:#}",
                                    handle.repo_name
                                )));
                            }
                            handle.vcs.replay_run(run, Some(after)).await?
                        }
                        Err(err) => return Err(err),
                    };
                let Some(last) = replayed.commits.last() else {
                    return Ok(None);
                };
                let new_commits: Vec<String> = replayed
                    .commits
                    .iter()
                    .map(|c| c.change.commit_id.clone())
                    .collect();
                let head = match handle
                    .vcs
                    .push_branch(
                        remote,
                        branch,
                        Some(expected_head),
                        last.copy.clone(),
                    )
                    .await
                {
                    Ok(head) => head,
                    Err(error) => {
                        return Err(self
                            .explain_push(error, &forge_repo)
                            .await);
                    }
                };
                Ok(Some((head, last.change.change_id.clone(), new_commits)))
            }
            .await;

            match step_result {
                Ok(Some((head, change, new_commits))) => {
                    open_list[idx].head = head;
                    open_list[idx].change = change;
                    open_list[idx].published_commits.extend(new_commits);
                    open_list[idx].push_error = None;
                    any_pushed = true;
                    let record = ShippedRecord {
                        prs: open_list.clone(),
                        local_bookmarks: local_bookmarks.clone(),
                        merged: false,
                        progress: Vec::new(),
                    };
                    self.port
                        .persist_open_record(run, &record, true, None)
                        .await?;
                }
                Ok(None) => {
                    if open_list[idx].push_error.take().is_some() {
                        let record = ShippedRecord {
                            prs: open_list.clone(),
                            local_bookmarks: local_bookmarks.clone(),
                            merged: false,
                            progress: Vec::new(),
                        };
                        self.port
                            .persist_open_record(run, &record, false, None)
                            .await?;
                    }
                }
                Err(error) => {
                    let msg = format!("{error:#}");
                    open_list[idx].push_error = Some(msg.clone());
                    let record = ShippedRecord {
                        prs: open_list.clone(),
                        local_bookmarks: local_bookmarks.clone(),
                        merged: false,
                        progress: Vec::new(),
                    };
                    self.port
                        .persist_open_record(run, &record, false, None)
                        .await?;
                    errors.push((forge_repo, msg));
                }
            }
        }

        if any_pushed && !local_bookmarks.is_empty() {
            let mut local_changed = false;
            for local in &mut local_bookmarks {
                if let Ok(Some(vcs)) = self.port.local_repo(&local.repo).await
                    && vcs.has_run_commits(run).await.unwrap_or(false)
                    && let Ok(Some(target)) = vcs
                        .keep_local_bookmark_cas(
                            run,
                            &local.bookmark,
                            local.target.as_deref(),
                        )
                        .await
                    && local.target.as_deref() != Some(target.as_str())
                {
                    local.target = Some(target);
                    local_changed = true;
                }
            }
            if local_changed {
                let record = ShippedRecord {
                    prs: open_list.clone(),
                    local_bookmarks: local_bookmarks.clone(),
                    merged: false,
                    progress: Vec::new(),
                };
                self.port
                    .persist_open_record(run, &record, false, None)
                    .await?;
            }
        }

        Ok(PushLaterOutcome {
            open_list,
            local_bookmarks,
            any_pushed,
            errors,
        })
    }

    /// Polls live status across all non-merged PRs (including Closed PRs so
    /// external reopens are observed — issue #17) without mutating host state.
    pub async fn poll_pull_requests(
        &self,
        mut list: Vec<OpenPr>,
    ) -> anyhow::Result<PollOutcome> {
        let forge = self.port.forge().ok_or_else(no_forge_err)?;
        let mut changed = false;

        for pr in &mut list {
            // Issue #17: only skip Merged; poll Closed PRs so reopens are seen.
            if matches!(pr.state, PrState::Merged { .. }) {
                continue;
            }
            let before = pr.clone();
            let next_state =
                match forge.pull_status(&pr.forge_repo, pr.number).await {
                    Ok(status) => match status.state {
                        PullState::Merged => {
                            pr.draft = false;
                            pr.push_error = None;
                            PrState::Merged {
                                number: pr.number,
                                url: pr.url.clone(),
                            }
                        }
                        PullState::Closed => {
                            pr.draft = false;
                            PrState::Closed {
                                number: pr.number,
                                url: pr.url.clone(),
                            }
                        }
                        PullState::Open | PullState::Draft => {
                            pr.draft = status.state == PullState::Draft;
                            if !status.head_sha.is_empty() {
                                pr.head = status.head_sha;
                            }
                            pr.checks_on = Some(pr.head.clone());
                            PrState::Opened {
                                number: pr.number,
                                url: pr.url.clone(),
                                checks: map_checks(status.checks),
                                review: map_review(status.review),
                                mergeable: status.mergeable.unwrap_or(true),
                            }
                        }
                    },
                    Err(_) => {
                        let checks =
                            forge.checks(&pr.forge_repo, &pr.head).await?;
                        pr.checks_on = Some(pr.head.clone());
                        PrState::Opened {
                            number: pr.number,
                            url: pr.url.clone(),
                            checks: map_checks(checks),
                            review: Review::None,
                            mergeable: true,
                        }
                    }
                };
            pr.state = next_state;
            // Issue #2: compare full OpenPr (draft, head, state, etc.).
            if *pr != before {
                changed = true;
            }
        }

        let all_merged = !list.is_empty()
            && list
                .iter()
                .all(|pr| matches!(pr.state, PrState::Merged { .. }));
        Ok(PollOutcome {
            open_list: list,
            changed,
            all_merged,
        })
    }

    /// Merges all non-merged pull requests guarded by `head` SHA, refusing
    /// active runs, draft PRs (issue #29), and unshipped local work (issue #4),
    /// and persisting each merged PR immediately (issue #28).
    pub async fn merge_pull_requests(
        &self,
        run: &RunId,
        mut list: Vec<OpenPr>,
        local_bookmarks: Vec<LocalBookmark>,
        method: MergeMethod,
    ) -> anyhow::Result<MergeOutcome> {
        if self.port.is_running(run) {
            anyhow::bail!(
                "{} is still running; merge once its turn finishes",
                run.0
            );
        }

        // Issue #29: reject if any non-merged PR (primary or sibling) is draft.
        for pr in &list {
            if !matches!(pr.state, PrState::Merged { .. }) && pr.draft {
                anyhow::bail!(
                    "Cannot merge: {}#{} is still a draft pull request",
                    pr.forge_repo,
                    pr.number
                );
            }
        }

        // Issue #4: refuse before any forge call if unshipped local work exists.
        if let Some(reason) =
            self.unshipped_work(run, &list, &local_bookmarks).await?
        {
            anyhow::bail!(
                "Cannot merge {}: {reason}. Push or ship your latest local \
                 work before merging.",
                run.0
            );
        }

        let forge = self.port.forge().ok_or_else(no_forge_err)?;

        for idx in 0..list.len() {
            if matches!(list[idx].state, PrState::Merged { .. }) {
                continue;
            }
            forge
                .merge_pull(
                    &list[idx].forge_repo,
                    list[idx].number,
                    &list[idx].head,
                    method,
                )
                .await?;
            list[idx].state = PrState::Merged {
                number: list[idx].number,
                url: list[idx].url.clone(),
            };
            list[idx].draft = false;
            list[idx].push_error = None;

            // Issue #28: immediately persist partial merge progress.
            let partial = ShippedRecord {
                prs: list.clone(),
                local_bookmarks: local_bookmarks.clone(),
                merged: false,
                progress: Vec::new(),
            };
            self.port
                .persist_open_record(run, &partial, false, Some("updated"))
                .await?;
        }

        let all_merged = !list.is_empty()
            && list
                .iter()
                .all(|pr| matches!(pr.state, PrState::Merged { .. }));
        Ok(MergeOutcome {
            open_list: list,
            all_merged,
        })
    }

    /// Finalizes a run whose PR set is fully merged, fetching upstream in each
    /// repo and deferring finalization if unshipped local work or an active
    /// turn remains (issue #4).
    pub async fn finalize_merged_run(
        &self,
        run: &RunId,
        mut list: Vec<OpenPr>,
        local_bookmarks: Vec<LocalBookmark>,
    ) -> anyhow::Result<FinalizeOutcome> {
        for pr in &mut list {
            pr.state = PrState::Merged {
                number: pr.number,
                url: pr.url.clone(),
            };
            pr.draft = false;
            pr.push_error = None;
        }
        let prs_count = list.len();
        let repo_names: Vec<String> =
            list.iter().map(|p| p.repo_name.clone()).collect();

        // Fetch `origin/<default-branch>` in each merged repo so local
        // `main` advances cleanly from GitHub.
        for repo_name in &repo_names {
            let _ = self.port.update_repo(repo_name).await;
        }

        // Issue #4: if unshipped local work exists or the run is still active,
        // keep workspaces and keep the run non-finalized across restarts.
        if self
            .unshipped_work(run, &list, &local_bookmarks)
            .await?
            .is_some()
        {
            let record = ShippedRecord {
                prs: list,
                local_bookmarks,
                merged: false,
                progress: Vec::new(),
            };
            self.port
                .persist_open_record(run, &record, false, Some("merged"))
                .await?;
            return Ok(FinalizeOutcome::DeferredUnshipped(record));
        }

        let record = ShippedRecord {
            prs: list,
            local_bookmarks,
            merged: true,
            progress: Vec::new(),
        };
        let total_prs = prs_count.max(record.local_bookmarks.len());
        self.port
            .persist_finalized_record(run, &record, total_prs, repo_names)
            .await?;
        Ok(FinalizeOutcome::Finalized { record, prs_count })
    }
}

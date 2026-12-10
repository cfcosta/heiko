//! Multi-repository pull request shipping, live iteration on open PRs,
//! CI/review status syncing, and head-SHA-guarded merging (ADR 0023,
//! ADR 0077).
//!
//! Local `main` is never mutated by runs or landings: GitHub-backed
//! repositories replay onto `origin/<default-branch>` and push `heiko/*`
//! PR branches, while local-only repositories record `ship/*` bookmarks.

use std::collections::{BTreeMap, HashSet};

use heiko_ui_plugin::{
    forge::{
        Checks as ForgeChecks,
        MergeMethod,
        OpenPull,
        Opened,
        PullState,
        ReviewDecision,
    },
    points::IssuePr,
    pr_draft::{PR_DRAFT, PrDraftCommit, PrDraftInput},
    vcs::{After, Newest, PublishedHistoryRewritten},
};

use super::{run_table::DraftSnapshot, *};
use crate::pull_request::{
    Checks,
    LocalBookmark,
    PrCommit,
    PrDraftEdit,
    PrState,
    PullRequest,
    RepoPullRequest,
    Review,
};

/// SQLite plugin entry tag under which shipped PR sets and local
/// bookmarks are persisted across restarts (ADR 0077).
pub const SHIPPED_RECORD: &str = "heiko-shipped";

/// Dirty runs/workspaces awaiting a coalesced keep-pushing pass (issue #33).
#[derive(Default)]
pub(super) struct KeepPushDirty {
    pub(super) runs: HashSet<RunId>,
    pub(super) workspaces: HashSet<String>,
}

/// A pull request opened from a run, tracked on the host for follow-up
/// pushes, status polling, and merging.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct OpenPr {
    pub(super) repo_name: String,
    pub(super) forge_repo: String,
    pub(super) branch: String,
    pub(super) base: String,
    pub(super) title: String,
    pub(super) body: String,
    pub(super) summary: String,
    pub(super) tests: Option<String>,
    pub(super) commits: Vec<PrCommit>,
    pub(super) draft: bool,
    pub(super) keep_pushing: bool,
    pub(super) number: u64,
    pub(super) url: String,
    /// The branch's commit SHA on the forge, and the jj change id of the
    /// run's last commit in it.
    pub(super) head: String,
    pub(super) change: String,
    /// Source `commit_id`s (oldest first) already published to this PR up to
    /// and including `change` (issue #18).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) published_commits: Vec<String>,
    /// Last follow-up push error for this repository, if any (issues #3, #33).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) push_error: Option<String>,
    pub(super) state: PrState,
}

/// Per-repository shipping state persisted during a multi-repo ship so
/// interrupted pushes or PR creations resume without duplicates (issue #1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum RepoShipState {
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
pub(super) struct RepoShipProgress {
    pub(super) repo_name: String,
    pub(super) forge_repo: String,
    pub(super) branch: String,
    pub(super) base: String,
    pub(super) title: String,
    pub(super) body: String,
    pub(super) summary: String,
    pub(super) tests: Option<String>,
    pub(super) commits: Vec<PrCommit>,
    pub(super) draft: bool,
    pub(super) keep_pushing: bool,
    pub(super) state: RepoShipState,
}

impl RepoShipProgress {
    fn to_repo_pull_request(&self) -> RepoPullRequest {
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
                }
            }
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ShippedRecord {
    pub(super) prs: Vec<OpenPr>,
    #[serde(default)]
    pub(super) local_bookmarks: Vec<LocalBookmark>,
    #[serde(default)]
    pub(super) merged: bool,
    /// Per-repo progress while a multi-repo ship is in flight or
    /// interrupted before all PRs are opened (issue #1).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) progress: Vec<RepoShipProgress>,
}

impl ShippedRecord {
    pub(super) fn to_pull_request(&self) -> Option<PullRequest> {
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

    fn to_issue_prs(&self) -> Vec<IssuePr> {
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

fn map_checks(checks: ForgeChecks) -> Checks {
    match checks {
        ForgeChecks::Running => Checks::Running,
        ForgeChecks::Passed => Checks::Passed,
        ForgeChecks::Failed => Checks::Failed,
        ForgeChecks::None => Checks::None,
    }
}

fn map_review(review: ReviewDecision) -> Review {
    match review {
        ReviewDecision::None => Review::None,
        ReviewDecision::Pending => Review::Pending,
        ReviewDecision::Approved => Review::Approved,
        ReviewDecision::ChangesRequested => Review::ChangesRequested,
    }
}

fn sanitize_branch_tail(raw: &str) -> String {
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
fn allocate_local_bookmark(tail: &str, existing: &[String]) -> String {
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

impl Host {
    /// Configures the fast and idle PR status polling intervals (for tests).
    pub fn with_pr_poll_cadence(
        mut self,
        fast: std::time::Duration,
        idle: std::time::Duration,
    ) -> Self {
        self.pr_poll_fast = fast;
        self.pr_poll_idle = idle;
        self
    }

    /// Registers a weak/channel-free `on_commit` hook on a chat run's
    /// workspace so mid-turn `vcs_commit` and post-`RunEnd` `commit_pending`
    /// trigger coalesced keep-pushing without holding `Arc<Host>` (issue #33).
    pub(super) fn attach_keep_push_commit_hook(
        &self,
        workspace_name: String,
        workspace: &dyn RunWorkspace,
    ) {
        let dirty = self.keep_push_dirty.clone();
        let wanted = self.keep_push_wanted.clone();
        workspace.turns().on_commit(move |_| {
            dirty
                .lock()
                .expect("not poisoned")
                .workspaces
                .insert(workspace_name.clone());
            wanted.notify_one();
        });
    }

    /// Enqueues `run` for a coalesced keep-pushing pass (issue #33).
    pub(super) fn notify_keep_push(&self, run: &RunId) {
        self.keep_push_dirty
            .lock()
            .expect("not poisoned")
            .runs
            .insert(run.clone());
        self.keep_push_wanted.notify_one();
    }

    /// Per-run async lock serializing ship, follow-up push, merge, and
    /// status-refresh writes (issue #50).
    fn shipping_lock(&self, run: &RunId) -> Arc<tokio::sync::Mutex<()>> {
        self.run_table().entry(run).shipping_lock.clone()
    }

    fn emit_pr_update(&self, run: &RunId, record: &ShippedRecord) {
        if let Some(pr) = record.to_pull_request() {
            let _ = self.pr_update_tx.send((run.clone(), pr));
        }
    }

    /// Resolves all repository slots mounted for `run`, falling back to its
    /// home repository when `repos_of(run)` is empty.
    async fn mounted_slots_of(
        &self,
        run: &RunId,
    ) -> anyhow::Result<(RepoSlot, Vec<RepoSlot>)> {
        let home = self.slot_of_run(run).await?;
        let mut repo_ids = self.repos_of(run).await?;
        if repo_ids.is_empty() {
            repo_ids.push(home.id.clone());
        }
        let mut mounted = Vec::new();
        for id in &repo_ids {
            if let Some(name) = self.name_of(id)
                && let Some(slot) = self.slot(&name)
            {
                mounted.push(slot);
            }
        }
        if mounted.is_empty() {
            mounted.push(home.clone());
        }
        Ok((home, mounted))
    }

    /// Captures `(repo_name -> run_head commit_id)` for every repository
    /// mounted for `run` so `ship_pull_requests` can detect stale drafts
    /// (issue #37).
    async fn capture_draft_snapshot(
        &self,
        run: &RunId,
    ) -> anyhow::Result<DraftSnapshot> {
        let (_, mounted) = self.mounted_slots_of(run).await?;
        let mut snapshot = BTreeMap::new();
        for slot in mounted {
            let repository = slot.repository().await?;
            let head = repository.run_head(run).await?;
            snapshot.insert(slot.name, head);
        }
        Ok(snapshot)
    }

    /// Checks whether `run` has any local work not yet represented on the
    /// remote PRs / local bookmarks (issue #4):
    /// - active turn still running
    /// - uncommitted edits in any repo workspace
    /// - commits in a repository that has neither an open PR nor a matching
    ///   local bookmark
    /// - commits in a PR repository beyond `open.change` or rewritten
    ///   published commits
    pub(super) async fn unshipped_work(
        &self,
        run: &RunId,
        open_list: &[OpenPr],
        local_bookmarks: &[LocalBookmark],
    ) -> anyhow::Result<Option<String>> {
        if self.is_running(run) {
            return Ok(Some(format!("{} is still running", run.0)));
        }
        let (_, mounted) = self.mounted_slots_of(run).await?;
        let workspace = self
            .session(run, |s| s.workspace.clone())
            .or(self.workspace_of(run).await.ok());

        for slot in mounted {
            let repository = slot.repository().await?;
            // 1. Uncommitted edits in this repo's run workspace.
            if let Some(ws) = &workspace
                && repository.workspace_dir(ws).exists()
                && matches!(
                    repository.newest(run, ws).await?,
                    Newest::Uncommitted
                )
            {
                return Ok(Some(format!(
                    "{} has uncommitted local edits",
                    slot.name
                )));
            }

            let stack = repository.run_stack(run).await?;
            if stack.is_empty() {
                continue;
            }

            let forge_name = self.forge_of(&slot.name);
            if let Some(pr) = open_list.iter().find(|p| {
                p.repo_name == slot.name
                    || forge_name.as_deref().is_some_and(|f| f == p.forge_repo)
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
                                slot.name,
                                current.len() - expected.len()
                            )));
                        }
                        return Ok(Some(format!(
                            "{} has local commit changes that differ from \
                             its published PR",
                            slot.name
                        )));
                    }
                } else if stack.last().map(|c| c.change_id.as_str())
                    != Some(pr.change.as_str())
                {
                    return Ok(Some(format!(
                        "{} has unpushed commits beyond its PR",
                        slot.name
                    )));
                }
            } else if let Some(local) =
                local_bookmarks.iter().find(|b| b.repo == slot.name)
            {
                // 3. Local-only repo with a ship/* bookmark: check if head
                //    advanced past the bookmarked commit.
                if let Some(expected_target) = &local.target {
                    let tip = stack.last().map(|c| c.commit_id.as_str());
                    if tip != Some(expected_target.as_str()) {
                        return Ok(Some(format!(
                            "{} has unshipped commits beyond {}",
                            slot.name, local.bookmark
                        )));
                    }
                }
            } else {
                // 4. Repo has commits but was never included in any PR or
                //    local bookmark.
                return Ok(Some(format!(
                    "{} has local commits that were never shipped",
                    slot.name
                )));
            }
        }
        Ok(None)
    }

    /// A failed push of a pull request's branch to `full_name`: one the
    /// forge refused (an HTTP 403) says why in the forge's words, what a
    /// person reads in place of Git's answer; any other, as it is.
    async fn explain_push(
        &self,
        error: anyhow::Error,
        full_name: &str,
    ) -> anyhow::Error {
        match self.forge() {
            Some(forge) if refused(&error) => {
                anyhow::anyhow!(forge.push_refused(full_name).await)
            }
            _ => error,
        }
    }

    /// Where `repo` pushes: its repository on the forge, with the
    /// forge's sign-in.
    pub(super) async fn forge_remote(
        &self,
        repo: &str,
    ) -> anyhow::Result<Remote> {
        if let Some(error) = self.local_has_no_remote(repo) {
            return Err(error);
        }
        let forge = self.forge().ok_or_else(no_forge)?;
        let full_name = self.forge_of(repo).ok_or_else(|| {
            anyhow::anyhow!("{repo} was not cloned from {}", forge.name())
        })?;
        forge.remote(&full_name).await
    }

    /// Writes a multi-repository pull request draft set from `run` (ADR
    /// 0077): fetches `origin/<default-branch>` and replays commits across
    /// every touched GitHub repository (aborting before pushing if any
    /// repository conflicts or fetch fails), and prepares unique
    /// `ship/<issue-or-slug>` bookmarks for touched local-only repositories.
    pub async fn prepare_pull_request(
        &self,
        run: &RunId,
    ) -> anyhow::Result<PullRequest> {
        let (home, mounted) = self.mounted_slots_of(run).await?;

        let issue_head = self.issue_head_of(run).await;
        let issue_id = issue_head.as_ref().map(|h| h.id.clone());
        let issue_title = issue_head
            .as_ref()
            .map(|h| h.title.clone())
            .filter(|t| !t.trim().is_empty());

        let view = self
            .history()
            .await?
            .into_iter()
            .find(|view| &view.id == run);
        let prompt = view
            .as_ref()
            .and_then(|view| {
                view.items.iter().find_map(|item| match item {
                    crate::view::Item::User(text) => Some(text.clone()),
                    _ => None,
                })
            })
            .unwrap_or_default();
        let answer = view
            .as_ref()
            .and_then(|view| view.last_text().map(str::to_owned))
            .unwrap_or_default();
        let turns = view.as_ref().map_or(0, |view| view.turn);
        let run_title = self.title_of(run).await?;
        let slug = branch_slug(&prompt);
        let tail = sanitize_branch_tail(issue_id.as_deref().unwrap_or(&slug));

        struct TouchedForge {
            repo_name: String,
            forge_repo: String,
            base: String,
            changed: usize,
            commits: Vec<PrCommit>,
        }
        let mut touched_forge: Vec<TouchedForge> = Vec::new();
        let mut local_bookmarks: Vec<LocalBookmark> = Vec::new();
        let mut draft_snapshot = DraftSnapshot::new();

        for (idx, slot) in mounted.iter().enumerate() {
            let repository = slot.repository().await?;
            let run_head = repository.run_head(run).await?;
            draft_snapshot.insert(slot.name.clone(), run_head);

            let has_commits = repository.has_run_commits(run).await?;
            // In a multi-repo project, untouched repositories are skipped.
            // In a single-repo project with 0 commits, still run replay on
            // the primary repo if forge-backed so callers get consistent
            // empty/conflict diagnostics.
            if !has_commits && (mounted.len() > 1 || idx > 0) {
                continue;
            }
            let is_forge = self.local_has_no_remote(&slot.name).is_none()
                && self.forge_of(&slot.name).is_some();
            if is_forge {
                let _forge = self.forge().ok_or_else(no_forge)?;
                let forge_repo =
                    self.forge_of(&slot.name).expect("checked is_some");
                let remote = self.forge_remote(&slot.name).await?;
                // Issue #6: propagate upstream fetch errors visibly.
                repository.update(remote).await.map_err(|error| {
                    anyhow::anyhow!(
                        "Could not fetch upstream for {} ({forge_repo}): \
                         {error:#}",
                        slot.name
                    )
                })?;
                // Issue #48: refuse before pushing when remote has no base.
                if !repository.has_upstream().await? {
                    let base = repository
                        .trunk_name()
                        .await
                        .unwrap_or_else(|_| "main".into());
                    anyhow::bail!(
                        "Cannot open a pull request for {} ({forge_repo}): \
                         remote base branch `{base}` does not exist yet. \
                         Initialize `{base}` on the remote first, then retry \
                         shipping.",
                        slot.name
                    );
                }
                let replayed = repository.replay_run(run, None).await?;
                let commits = replayed
                    .commits
                    .iter()
                    .map(|commit| PrCommit {
                        title: commit
                            .change
                            .description
                            .lines()
                            .next()
                            .unwrap_or_default()
                            .to_owned(),
                        added: commit.added,
                        removed: commit.removed,
                    })
                    .collect::<Vec<_>>();
                if commits.is_empty() && mounted.len() > 1 {
                    continue;
                }
                let base = repository.trunk_name().await?;
                touched_forge.push(TouchedForge {
                    repo_name: slot.name.clone(),
                    forge_repo,
                    base,
                    changed: replayed.changed,
                    commits,
                });
            } else if has_commits {
                // Issue #5: allocate a unique non-colliding `ship/<tail>`.
                let existing = repository.local_bookmarks("ship/").await?;
                let bookmark = allocate_local_bookmark(&tail, &existing);
                local_bookmarks.push(LocalBookmark {
                    repo: slot.name.clone(),
                    bookmark,
                    target: None,
                });
            }
        }

        if touched_forge.is_empty() {
            if !local_bookmarks.is_empty() {
                let first = &local_bookmarks[0];
                let draft = PullRequest {
                    repo: String::new(),
                    repo_name: first.repo.clone(),
                    head: first.bookmark.clone(),
                    base: "local".into(),
                    mergeable: true,
                    summary: format!(
                        "{} local {}",
                        local_bookmarks.len(),
                        if local_bookmarks.len() == 1 {
                            "repository"
                        } else {
                            "repositories"
                        }
                    ),
                    title: issue_title.unwrap_or(run_title),
                    body: answer,
                    keep_pushing: true,
                    state: PrState::Draft,
                    local_bookmarks,
                    ..PullRequest::default()
                };
                self.run_table()
                    .entry(run)
                    .shipping
                    .save_draft(draft.clone(), draft_snapshot);
                return Ok(draft);
            }
            if let Some(error) = self.local_has_no_remote(&home.name) {
                return Err(error);
            }
            let forge = self.forge().ok_or_else(no_forge)?;
            anyhow::bail!(
                "Pull requests need a repository cloned from {}; {} has no \
                 shippable commits",
                forge.name(),
                home.name
            );
        }

        let drafter = self
            .slots
            .lock()
            .expect("not poisoned")
            .get(&PR_DRAFT)
            .ok_or_else(|| {
            anyhow::anyhow!(
                "no plugin fills {}; enable `heiko-pr-draft` to compose \
                     pull request drafts",
                PR_DRAFT.name()
            )
        })?;

        let all_forge_names: Vec<String> =
            touched_forge.iter().map(|t| t.forge_repo.clone()).collect();

        let mut drafted_repos: Vec<RepoPullRequest> =
            Vec::with_capacity(touched_forge.len());
        let mut first_draft_flag = false;
        let mut first_keep_pushing = true;

        for (idx, item) in touched_forge.into_iter().enumerate() {
            let closes: Vec<String> = issue_head
                .as_ref()
                .map(|head| {
                    head.github_issues
                        .iter()
                        .filter(|gh| gh.repo == item.forge_repo)
                        .map(|gh| format!("{}#{}", gh.repo, gh.number))
                        .collect()
                })
                .unwrap_or_default();
            let sibling_repos: Vec<String> = all_forge_names
                .iter()
                .filter(|name| **name != item.forge_repo)
                .cloned()
                .collect();
            let composed = drafter
                .draft(PrDraftInput {
                    repo: item.forge_repo.clone(),
                    base: item.base.clone(),
                    run_id: run.0.to_string(),
                    run_title: run_title.clone(),
                    slug: slug.clone(),
                    prompt: prompt.clone(),
                    answer: answer.clone(),
                    turns,
                    changed: item.changed,
                    commits: item
                        .commits
                        .iter()
                        .map(|c| PrDraftCommit {
                            title: c.title.clone(),
                            added: c.added,
                            removed: c.removed,
                        })
                        .collect(),
                    issue_id: issue_id.clone(),
                    issue_title: issue_title.clone(),
                    closes,
                    sibling_repos,
                })
                .await?;
            if idx == 0 {
                first_draft_flag = composed.draft;
                first_keep_pushing = composed.keep_pushing;
            }
            drafted_repos.push(RepoPullRequest {
                repo: item.forge_repo,
                repo_name: item.repo_name,
                head: composed.head,
                base: item.base,
                mergeable: true,
                summary: composed.summary,
                tests: composed.tests,
                title: composed.title,
                body: composed.body,
                commits: item.commits,
                draft: composed.draft,
                push_error: None,
                state: PrState::Draft,
            });
        }

        let mut iter = drafted_repos.into_iter();
        let first = iter.next().expect("non-empty");
        let siblings: Vec<RepoPullRequest> = iter.collect();
        let draft = PullRequest {
            repo: first.repo,
            repo_name: first.repo_name,
            head: first.head,
            base: first.base,
            mergeable: first.mergeable,
            summary: first.summary,
            tests: first.tests,
            title: first.title,
            body: first.body,
            commits: first.commits,
            draft: first_draft_flag,
            keep_pushing: first_keep_pushing,
            push_error: None,
            state: PrState::Draft,
            siblings,
            local_bookmarks,
        };
        self.run_table()
            .entry(run)
            .shipping
            .save_draft(draft.clone(), draft_snapshot);
        Ok(draft)
    }

    /// The draft written for `run`, if any.
    pub fn draft(&self, run: &RunId) -> Option<PullRequest> {
        self.run_table()
            .get(run)
            .and_then(|entry| entry.shipping.draft().cloned())
    }

    /// Ships all repositories in `draft` resumably (ADR 0077, issues #1, #5,
    /// #6, #18, #37, #48, #50):
    /// 1. Validates the run is idle and unchanged since `prepare_pull_request`
    ///    (when starting fresh).
    /// 2. Fetches upstream, checks the remote base exists, and replays every
    ///    pending forge repository before pushing any branch.
    /// 3. Records unique `ship/<slug>` bookmarks in touched local-only
    ///    repositories with CAS protection.
    /// 4. Pushes branches and opens pull requests on GitHub, persisting
    ///    [`ShippedRecord`] after EACH push and EACH PR open so retries and
    ///    restarts resume cleanly without duplicates.
    #[allow(clippy::too_many_arguments)]
    pub async fn ship_pull_requests(
        &self,
        run: &RunId,
        draft: &PullRequest,
        title: &str,
        body: &str,
        as_draft: bool,
        keep_pushing: bool,
        reviewers: &[String],
        sibling_edits: &[PrDraftEdit],
    ) -> anyhow::Result<(PullRequest, Option<(Opened, String)>)> {
        let shipping_lock = self.shipping_lock(run);
        let _guard = shipping_lock.lock().await;

        struct ReadyPush {
            repository: Arc<dyn Repository>,
            remote: Remote,
            copy: String,
            change: String,
            published_commits: Vec<String>,
        }

        let (resuming, mut progress, mut local_bookmarks, saved_snapshot) = {
            let rt = self.run_table();
            let entry = rt.get(run);
            if let Some((prog, locals)) =
                entry.and_then(|e| e.shipping.shipping_progress())
            {
                (
                    true,
                    prog.to_vec(),
                    locals.to_vec(),
                    entry
                        .and_then(|e| e.shipping.draft_snapshot())
                        .cloned()
                        .unwrap_or_default(),
                )
            } else {
                (
                    false,
                    Vec::new(),
                    draft.local_bookmarks.clone(),
                    entry
                        .and_then(|e| e.shipping.draft_snapshot())
                        .cloned()
                        .unwrap_or_default(),
                )
            }
        };

        if !resuming {
            // Issue #37: revalidate run & touched-repo set before any writes.
            if self.is_running(run) {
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
                });
            }
            for sib in &draft.siblings {
                let mut next = sib.clone();
                if let Some(edit) =
                    sibling_edits.iter().find(|e| e.repo == sib.repo)
                {
                    if !edit.title.trim().is_empty() {
                        next.title = edit.title.clone();
                    }
                    next.body = edit.body.clone();
                }
                next.draft = as_draft;
                targets.push(next);
            }

            for target in targets {
                progress.push(RepoShipProgress {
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
                });
            }
        }

        // Phase 1: fetch upstream, verify base branch exists, and replay every
        // still-Pending forge repo BEFORE pushing any branch (issues #6, #48).
        let mut ready_pushes: Vec<Option<ReadyPush>> =
            (0..progress.len()).map(|_| None).collect();
        for (idx, item) in progress.iter_mut().enumerate() {
            if !matches!(item.state, RepoShipState::Pending) {
                continue;
            }
            let slot = self
                .resolve_pr_slot(run, &item.repo_name, &item.forge_repo)
                .await?;
            item.repo_name = slot.name.clone();
            let repository = slot.repository().await?;
            let remote = self.forge_remote(&slot.name).await?;
            repository.update(remote.clone()).await.map_err(|error| {
                anyhow::anyhow!(
                    "Could not fetch upstream for {} ({}): {error:#}",
                    slot.name,
                    item.forge_repo
                )
            })?;
            if !repository.has_upstream().await? {
                anyhow::bail!(
                    "Cannot open a pull request for {} ({}): remote base \
                     branch `{}` does not exist on the remote. Initialize \
                     `{}` on the remote first, then retry shipping.",
                    slot.name,
                    item.forge_repo,
                    item.base,
                    item.base
                );
            }
            let replayed = repository.replay_run(run, None).await?;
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
                repository,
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
            if let Some(slot) = self.slot(&local.repo) {
                let repository = slot.repository().await?;
                if let Some(commit_hex) = repository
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
            // Local-only shipping: record as completed and clean up workspaces.
            let record = ShippedRecord {
                prs: Vec::new(),
                local_bookmarks,
                merged: true,
                progress: Vec::new(),
            };
            self.store_shipped(run, &record).await?;
            self.record_ending(
                run,
                &Ending::Merged {
                    prs: record.local_bookmarks.len(),
                },
            )
            .await?;
            self.run_table().entry(run).bump_shipping_epoch();
            self.cleanup_shipped_workspaces(run).await;
            self.notify_pr_stage(run, touched_repo_names, Vec::new(), "merged")
                .await;
            let shipped =
                record.to_pull_request().unwrap_or_else(|| draft.clone());
            return Ok((shipped, None));
        }

        // Phase 3: resumable per-repo push and PR creation (issue #1).
        let forge = self.forge().ok_or_else(no_forge)?;
        let persist_progress = |progress: &[RepoShipProgress],
                                local_bookmarks: &[LocalBookmark]|
         -> ShippedRecord {
            let opened_so_far: Vec<OpenPr> = progress
                .iter()
                .filter_map(|p| match &p.state {
                    RepoShipState::Opened(pr) => Some((**pr).clone()),
                    _ => None,
                })
                .collect();
            ShippedRecord {
                prs: opened_so_far,
                local_bookmarks: local_bookmarks.to_vec(),
                merged: false,
                progress: progress.to_vec(),
            }
        };

        for idx in 0..progress.len() {
            // Step 3a: push branch if still Pending.
            if matches!(progress[idx].state, RepoShipState::Pending) {
                let ready =
                    ready_pushes[idx].take().expect("preflighted Pending item");
                let head = match ready
                    .repository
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
                let partial = persist_progress(&progress, &local_bookmarks);
                {
                    let mut rt = self.run_table();
                    let entry = rt.entry(run);
                    entry.shipping.save_progress(
                        partial
                            .to_pull_request()
                            .unwrap_or_else(|| draft.clone()),
                        saved_snapshot.clone(),
                        progress.clone(),
                        local_bookmarks.clone(),
                    );
                    entry.bump_shipping_epoch();
                }
                self.store_shipped(run, &partial).await?;
                self.emit_pr_update(run, &partial);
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
                        reviewers: reviewers.to_vec(),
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
                    state: PrState::Opened {
                        number: opened.number,
                        url: opened.url,
                        checks: Checks::Running,
                        review: if reviewers.is_empty() {
                            Review::None
                        } else {
                            Review::Pending
                        },
                        mergeable: true,
                    },
                };
                progress[idx].state = RepoShipState::Opened(Box::new(open_pr));
                let partial = persist_progress(&progress, &local_bookmarks);
                {
                    let mut rt = self.run_table();
                    let entry = rt.entry(run);
                    entry.shipping.save_progress(
                        partial
                            .to_pull_request()
                            .unwrap_or_else(|| draft.clone()),
                        saved_snapshot.clone(),
                        progress.clone(),
                        local_bookmarks.clone(),
                    );
                    entry.bump_shipping_epoch();
                }
                self.store_shipped(run, &partial).await?;
                self.emit_pr_update(run, &partial);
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
            prs: opened_prs.clone(),
            local_bookmarks,
            merged: false,
            progress: Vec::new(),
        };
        self.store_shipped(run, &record).await?;
        {
            let mut rt = self.run_table();
            let entry = rt.entry(run);
            entry.shipping.open(opened_prs);
            entry.bump_shipping_epoch();
        }
        self.emit_pr_update(run, &record);

        let issue_prs = record.to_issue_prs();
        self.notify_pr_stage(run, touched_repo_names, issue_prs, "shipped")
            .await;

        let shipped =
            record.to_pull_request().expect("opened_prs is non-empty");
        Ok((shipped, first_opened))
    }

    /// Pushes `run`'s commits and opens the pull request(s), returning the
    /// primary opened PR and pushed head SHA.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_pull_request(
        &self,
        run: &RunId,
        draft: &PullRequest,
        title: &str,
        body: &str,
        as_draft: bool,
        keep_pushing: bool,
        reviewers: &[String],
    ) -> anyhow::Result<(Opened, String)> {
        let (_, first) = self
            .ship_pull_requests(
                run,
                draft,
                title,
                body,
                as_draft,
                keep_pushing,
                reviewers,
                &[],
            )
            .await?;
        first.ok_or_else(|| anyhow::anyhow!("No forge pull request was opened"))
    }

    /// Pushes the commits `run` made since its pull request set's last
    /// push across every tracked repository where `keep_pushing` is on.
    /// Persists each successful repository immediately and records per-repo
    /// errors so sibling pushes are never lost (issues #3, #18, #33, #50).
    /// Returns whether any branch advanced.
    pub async fn push_later_commits(
        &self,
        run: &RunId,
    ) -> anyhow::Result<bool> {
        let shipping_lock = self.shipping_lock(run);
        let _guard = shipping_lock.lock().await;

        let Some(mut open_list) = self
            .run_table()
            .get(run)
            .and_then(|entry| entry.shipping.open_prs().map(ToOwned::to_owned))
        else {
            return Ok(false);
        };
        let mut local_bookmarks = self
            .latest_shipped(run)
            .await
            .map(|r| r.local_bookmarks)
            .unwrap_or_default();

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
                let slot =
                    self.resolve_pr_slot(run, &repo_name, &forge_repo).await?;
                let repository = slot.repository().await?;
                let remote = self.forge_remote(&slot.name).await?;
                let replayed =
                    match repository.replay_run(run, Some(after.clone())).await
                    {
                        Ok(replayed) => replayed,
                        Err(err)
                            if err
                                .downcast_ref::<PublishedHistoryRewritten>()
                                .is_some() =>
                        {
                            // Issue #18: never mask rewritten published history.
                            return Err(err);
                        }
                        Err(_) => {
                            // An external commit on the PR branch (picked up by
                            // `refresh_pull_requests`) may not be in the local
                            // checkout yet; fetch from the remote and retry once.
                            let _ = self.update_repo(&slot.name).await;
                            repository.replay_run(run, Some(after)).await?
                        }
                    };
                let Some(last) = replayed.commits.last() else {
                    return Ok(None);
                };
                let new_commits: Vec<String> = replayed
                    .commits
                    .iter()
                    .map(|c| c.change.commit_id.clone())
                    .collect();
                let head = match repository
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
                    {
                        let mut rt = self.run_table();
                        let entry = rt.entry(run);
                        entry.shipping.update_open(open_list.clone());
                        entry.bump_shipping_epoch();
                        entry.pr_watch_wake.notify_one();
                    }
                    let record = ShippedRecord {
                        prs: open_list.clone(),
                        local_bookmarks: local_bookmarks.clone(),
                        merged: false,
                        progress: Vec::new(),
                    };
                    self.store_shipped(run, &record).await?;
                    self.emit_pr_update(run, &record);
                }
                Ok(None) => {
                    if open_list[idx].push_error.take().is_some() {
                        {
                            let mut rt = self.run_table();
                            let entry = rt.entry(run);
                            entry.shipping.update_open(open_list.clone());
                            entry.bump_shipping_epoch();
                        }
                        let record = ShippedRecord {
                            prs: open_list.clone(),
                            local_bookmarks: local_bookmarks.clone(),
                            merged: false,
                            progress: Vec::new(),
                        };
                        self.store_shipped(run, &record).await?;
                        self.emit_pr_update(run, &record);
                    }
                }
                Err(error) => {
                    let msg = format!("{error:#}");
                    open_list[idx].push_error = Some(msg.clone());
                    {
                        let mut rt = self.run_table();
                        let entry = rt.entry(run);
                        entry.shipping.update_open(open_list.clone());
                        entry.bump_shipping_epoch();
                    }
                    let record = ShippedRecord {
                        prs: open_list.clone(),
                        local_bookmarks: local_bookmarks.clone(),
                        merged: false,
                        progress: Vec::new(),
                    };
                    self.store_shipped(run, &record).await?;
                    self.emit_pr_update(run, &record);
                    errors.push((forge_repo, msg));
                }
            }
        }

        if any_pushed && !local_bookmarks.is_empty() {
            let mut local_changed = false;
            for local in &mut local_bookmarks {
                if let Some(slot) = self.slot(&local.repo)
                    && let Ok(repository) = slot.repository().await
                    && repository.has_run_commits(run).await.unwrap_or(false)
                    && let Ok(Some(target)) = repository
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
                    prs: open_list,
                    local_bookmarks,
                    merged: false,
                    progress: Vec::new(),
                };
                self.store_shipped(run, &record).await?;
                self.emit_pr_update(run, &record);
            }
        }

        if !errors.is_empty() {
            let summary = errors
                .iter()
                .map(|(repo, msg)| format!("{repo}: {msg}"))
                .collect::<Vec<_>>()
                .join("; ");
            anyhow::bail!("Follow-up push failed for {summary}");
        }
        Ok(any_pushed)
    }

    /// Whether `run` has an open pull request set that takes its later turns.
    pub fn keeps_pushing(&self, run: &RunId) -> bool {
        self.run_table()
            .get(run)
            .and_then(|entry| entry.shipping.open_prs())
            .is_some_and(|list| {
                list.iter()
                    .any(|open| open.keep_pushing && open.state.is_live())
            })
    }

    /// Number of currently open pull requests tracked on `repo_name`.
    pub fn open_pr_count(&self, repo_name: &str) -> u32 {
        let forge_name = self.forge_of(repo_name);
        let rt = self.run_table();
        let mut count = 0u32;
        for (_, entry) in rt.iter() {
            let Some(list) = entry.shipping.open_prs() else {
                continue;
            };
            for pr in list {
                if pr.state.is_live()
                    && (pr.repo_name == repo_name
                        || forge_name
                            .as_deref()
                            .is_some_and(|f| f == pr.forge_repo))
                {
                    count += 1;
                }
            }
        }
        count
    }

    /// How the checks on `run`'s primary opened pull request head stand.
    pub async fn pull_request_checks(
        &self,
        run: &RunId,
    ) -> anyhow::Result<Checks> {
        let open = self
            .run_table()
            .get(run)
            .and_then(|entry| entry.shipping.open_prs())
            .and_then(|list| list.first().cloned())
            .ok_or_else(|| anyhow::anyhow!("No pull request for the run"))?;
        let forge = self.forge().ok_or_else(no_forge)?;
        let checks = forge.checks(&open.forge_repo, &open.head).await?;
        Ok(map_checks(checks))
    }

    /// Polls live status (`pull_status`, falling back to `checks`) across
    /// all non-merged pull requests of `run` (including closed PRs so
    /// external reopens are observed — issue #17). Persists head-only and
    /// draft-only changes (issue #2), discards stale polls if `shipping_epoch`
    /// moved while awaiting the forge (issue #50), and skips destructive
    /// cleanup if unshipped local work exists when externally merged (issue #4).
    pub async fn refresh_pull_requests(
        &self,
        run: &RunId,
    ) -> anyhow::Result<(Option<PullRequest>, Option<usize>)> {
        let (epoch, mut list) = {
            let rt = self.run_table();
            let Some(entry) = rt.get(run) else {
                return Ok((None, None));
            };
            if entry.shipping.is_merged() {
                return Ok((None, None));
            }
            let Some(prs) = entry.shipping.open_prs() else {
                return Ok((None, None));
            };
            (entry.shipping_epoch, prs.to_vec())
        };

        let forge = self.forge().ok_or_else(no_forge)?;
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

        // Issue #50: acquire per-run shipping lock and verify epoch before
        // committing any state changes from this poll.
        let shipping_lock = self.shipping_lock(run);
        let _guard = shipping_lock.lock().await;

        let still_current = {
            let rt = self.run_table();
            rt.get(run).is_some_and(|entry| {
                entry.shipping_epoch == epoch
                    && !entry.shipping.is_merged()
                    && entry.shipping.open_prs().is_some()
            })
        };
        if !still_current {
            let current = self
                .latest_shipped(run)
                .await
                .and_then(|r| r.to_pull_request());
            return Ok((current, None));
        }

        let all_merged = !list.is_empty()
            && list
                .iter()
                .all(|pr| matches!(pr.state, PrState::Merged { .. }));
        if all_merged {
            let finalized = self.finalize_merged_run_locked(run, list).await?;
            let view = self
                .latest_shipped(run)
                .await
                .and_then(|r| r.to_pull_request());
            return Ok((view, finalized));
        }

        let local_bookmarks = self
            .latest_shipped(run)
            .await
            .map(|r| r.local_bookmarks)
            .unwrap_or_default();

        if changed {
            let applied = self
                .run_table()
                .entry(run)
                .try_apply_refresh(epoch, list.clone());
            if !applied {
                let current = self
                    .latest_shipped(run)
                    .await
                    .and_then(|r| r.to_pull_request());
                return Ok((current, None));
            }
            let record = ShippedRecord {
                prs: list.clone(),
                local_bookmarks,
                merged: false,
                progress: Vec::new(),
            };
            // Issue #2: propagate store_shipped errors instead of ignoring.
            self.store_shipped(run, &record).await?;
            self.emit_pr_update(run, &record);
            let repo_names: Vec<String> =
                list.iter().map(|p| p.repo_name.clone()).collect();
            self.notify_pr_stage(
                run,
                repo_names,
                record.to_issue_prs(),
                "updated",
            )
            .await;
            return Ok((record.to_pull_request(), None));
        }

        let record = ShippedRecord {
            prs: list,
            local_bookmarks,
            merged: false,
            progress: Vec::new(),
        };
        Ok((record.to_pull_request(), None))
    }

    /// Merges all non-merged pull requests in `run`'s set on the forge,
    /// guarded by each PR's expected `head` SHA, persisting each merged PR
    /// immediately (issue #28), refusing draft PRs (issue #29) and unshipped
    /// local work (issue #4) before any forge call, then finalizing once all
    /// PRs have merged (ADR 0077).
    pub async fn merge_pull_requests(
        &self,
        run: &RunId,
        method: MergeMethod,
    ) -> anyhow::Result<usize> {
        let shipping_lock = self.shipping_lock(run);
        let _guard = shipping_lock.lock().await;

        self.settle(run).await;
        if self.is_running(run) {
            anyhow::bail!(
                "{} is still running; merge once its turn finishes",
                run.0
            );
        }
        let mut list = self
            .run_table()
            .get(run)
            .and_then(|entry| entry.shipping.open_prs().map(ToOwned::to_owned))
            .ok_or_else(|| {
                anyhow::anyhow!("No open pull requests for {}", run.0)
            })?;
        let local_bookmarks = self
            .latest_shipped(run)
            .await
            .map(|r| r.local_bookmarks)
            .unwrap_or_default();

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

        let forge = self.forge().ok_or_else(no_forge)?;
        let repo_names: Vec<String> =
            list.iter().map(|p| p.repo_name.clone()).collect();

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
            {
                let mut rt = self.run_table();
                let entry = rt.entry(run);
                entry.shipping.update_open(list.clone());
                entry.bump_shipping_epoch();
            }
            let partial = ShippedRecord {
                prs: list.clone(),
                local_bookmarks: local_bookmarks.clone(),
                merged: false,
                progress: Vec::new(),
            };
            self.store_shipped(run, &partial).await?;
            self.emit_pr_update(run, &partial);
            self.notify_pr_stage(
                run,
                repo_names.clone(),
                partial.to_issue_prs(),
                "updated",
            )
            .await;
        }

        let all_merged = !list.is_empty()
            && list
                .iter()
                .all(|pr| matches!(pr.state, PrState::Merged { .. }));
        if !all_merged {
            return Ok(0);
        }
        let count = list.len();
        let _ = self.finalize_merged_run_locked(run, list).await?;
        Ok(count)
    }

    /// Finalizes a run whose PR set is fully merged. Returns `Ok(Some(count))`
    /// when the run was finalized and cleaned up, or `Ok(None)` when unshipped
    /// local work or an active turn kept the run non-finalized (issue #4).
    async fn finalize_merged_run_locked(
        &self,
        run: &RunId,
        mut list: Vec<OpenPr>,
    ) -> anyhow::Result<Option<usize>> {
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
        let local_bookmarks = self
            .latest_shipped(run)
            .await
            .map(|r| r.local_bookmarks)
            .unwrap_or_default();

        // Fetch `origin/<default-branch>` in each merged repo so local
        // `main` advances cleanly from GitHub!
        for repo_name in &repo_names {
            let _ = self.update_repo(repo_name).await;
        }

        // Issue #4: if unshipped local work exists or the run is still active,
        // keep workspaces and keep the run non-finalized across restarts!
        if self
            .unshipped_work(run, &list, &local_bookmarks)
            .await?
            .is_some()
        {
            let record = ShippedRecord {
                prs: list.clone(),
                local_bookmarks,
                merged: false,
                progress: Vec::new(),
            };
            self.store_shipped(run, &record).await?;
            {
                let mut rt = self.run_table();
                let entry = rt.entry(run);
                entry.shipping.update_open(list);
                entry.bump_shipping_epoch();
            }
            self.emit_pr_update(run, &record);
            self.notify_pr_stage(
                run,
                repo_names,
                record.to_issue_prs(),
                "merged",
            )
            .await;
            return Ok(None);
        }

        let record = ShippedRecord {
            prs: list,
            local_bookmarks,
            merged: true,
            progress: Vec::new(),
        };
        self.store_shipped(run, &record).await?;
        self.record_ending(
            run,
            &Ending::Merged {
                prs: prs_count.max(record.local_bookmarks.len()),
            },
        )
        .await?;
        {
            let mut rt = self.run_table();
            let entry = rt.entry(run);
            entry.shipping.mark_merged(prs_count);
            entry.bump_shipping_epoch();
        }
        self.emit_pr_update(run, &record);

        self.cleanup_shipped_workspaces(run).await;
        self.notify_pr_stage(run, repo_names, record.to_issue_prs(), "merged")
            .await;
        Ok(Some(prs_count))
    }

    async fn cleanup_shipped_workspaces(&self, run: &RunId) {
        let _ = self.detach_run_from_project_megamerge(run, false).await;
        let workspace = match self.session(run, |s| s.workspace.take()) {
            Some(ws) => Some(ws),
            None => self.workspace_of(run).await.ok(),
        };
        let mut repo_ids = self.repos_of(run).await.unwrap_or_default();
        if repo_ids.is_empty()
            && let Ok(home) = self.slot_of_run(run).await
        {
            repo_ids.push(home.id);
        }
        for repo_id in repo_ids {
            let Some(name) = self.name_of(&repo_id) else {
                continue;
            };
            let Some(slot) = self.slot(&name) else {
                continue;
            };
            let Ok(repository) = slot.repository().await else {
                continue;
            };
            if let Some(ws) = &workspace {
                self.workspace_closed(run, &repository.workspace_dir(ws))
                    .await;
                let _ = repository.forget_workspaces(vec![ws.clone()]).await;
            }
            let _ = repository.forget_run(run).await;
        }
        if let Some(ws) = workspace {
            let _ = tokio::fs::remove_dir_all(self.runs_dir().join(ws)).await;
        }
    }

    async fn resolve_pr_slot(
        &self,
        run: &RunId,
        repo_name: &str,
        forge_repo: &str,
    ) -> anyhow::Result<RepoSlot> {
        if !repo_name.is_empty()
            && let Some(slot) = self.slot(repo_name)
        {
            return Ok(slot);
        }
        let slots = self.catalog_state().repos.clone();
        for slot in slots {
            if self.forge_of(&slot.name).as_deref() == Some(forge_repo) {
                return Ok(slot);
            }
        }
        self.slot_of_run(run).await
    }

    pub(super) async fn store_shipped(
        &self,
        run: &RunId,
        record: &ShippedRecord,
    ) -> anyhow::Result<()> {
        self.store
            .append_turn(
                &run.0,
                &[Entry::Plugin {
                    plugin: SHIPPED_RECORD.to_owned(),
                    body: serde_json::to_string(record)?,
                }],
                TurnUsage::default(),
            )
            .await?;
        Ok(())
    }

    pub(super) async fn latest_shipped(
        &self,
        run: &RunId,
    ) -> Option<ShippedRecord> {
        let entries = self
            .store
            .plugin_entries(&run.0, SHIPPED_RECORD)
            .await
            .ok()?;
        entries
            .into_iter()
            .rev()
            .find_map(|(_, body)| serde_json::from_str(&body).ok())
    }

    /// Restores open and in-flight [`ShippedRecord`]s from SQLite into
    /// `RunTable` and returns all restored [`PullRequest`]s for the frontend.
    pub async fn restore_shipped_pull_requests(
        &self,
    ) -> Vec<(RunId, PullRequest)> {
        let Ok(entries) =
            self.store.plugin_entries_everywhere(SHIPPED_RECORD).await
        else {
            return Vec::new();
        };
        let mut latest: HashMap<String, ShippedRecord> = HashMap::new();
        for (run, body) in entries {
            if let Ok(record) = serde_json::from_str::<ShippedRecord>(&body) {
                latest.insert(run, record);
            }
        }
        let mut out = Vec::new();
        {
            let mut rt = self.run_table();
            for (run, record) in latest {
                let run_id = RunId(run.into());
                let view = record.to_pull_request();
                if !record.merged {
                    if !record.progress.is_empty()
                        && record.prs.len() < record.progress.len()
                    {
                        if let Some(draft) = view.clone() {
                            rt.entry(&run_id).shipping.restore_progress(
                                draft,
                                record.progress.clone(),
                                record.local_bookmarks.clone(),
                            );
                        }
                    } else if !record.prs.is_empty() {
                        rt.entry(&run_id)
                            .shipping
                            .restore_open(record.prs.clone());
                    }
                }
                if let Some(pr) = view {
                    out.push((run_id, pr));
                }
            }
        }
        out
    }
}

/// Ensures a single deduplicated, lifecycle-scoped PR status watcher is
/// running for `run` (issue #17). If one is already running, wakes it so
/// fresh pushes or state transitions poll immediately.
pub(super) fn ensure_pr_watcher(
    host: &Arc<Host>,
    run: RunId,
    out: super::driver::OutTx,
) {
    let wake = {
        let mut rt = host.run_table();
        let entry = rt.entry(&run);
        if entry.pr_watching {
            entry.pr_watch_wake.notify_one();
            return;
        }
        if entry.shipping.is_merged() || entry.shipping.open_prs().is_none() {
            return;
        }
        entry.pr_watching = true;
        entry.pr_watch_wake.clone()
    };
    let watch_host = host.clone();
    host.runtime.spawn(async move {
        watch_checks(watch_host, run, out, wake).await;
    });
}

struct WatchGuard {
    host: Arc<Host>,
    run: RunId,
}

impl Drop for WatchGuard {
    fn drop(&mut self) {
        if let Some(entry) = self.host.run_table().get_mut(&self.run) {
            entry.pr_watching = false;
        }
    }
}

/// Lifecycle-scoped PR status monitor (issue #17): polls on a fast cadence
/// while checks are `Checks::Running` and on a slower idle cadence while PRs
/// remain open/draft/closed, backing off on transient errors instead of
/// exiting permanently. Stops when all PRs merge, the channel closes, or the
/// host detaches.
pub(super) async fn watch_checks(
    host: Arc<Host>,
    run: RunId,
    out: super::driver::OutTx,
    wake: Arc<tokio::sync::Notify>,
) {
    let _guard = WatchGuard {
        host: host.clone(),
        run: run.clone(),
    };
    let mut consecutive_errors: u32 = 0;

    loop {
        if host.detach_token.is_cancelled() {
            return;
        }
        let delay = match host.refresh_pull_requests(&run).await {
            Ok((maybe_pr, merged)) => {
                consecutive_errors = 0;
                if let Some(pr) = &maybe_pr
                    && out
                        .send(super::driver::HostOut::Update(
                            HostUpdate::PullRequest {
                                run: run.clone(),
                                pr: Box::new(pr.clone()),
                            },
                        ))
                        .is_err()
                {
                    return;
                }
                if let Some(prs) = merged {
                    let _ = out.send(super::driver::HostOut::Update(
                        HostUpdate::PullRequestMerged { run, prs },
                    ));
                    return;
                }
                let Some(pr) = maybe_pr else {
                    return;
                };
                if pr.all_merged() {
                    return;
                }
                let checks_running =
                    pr.all_states().any(|(_, _, _, _, _, state)| {
                        matches!(
                            state,
                            PrState::Opened {
                                checks: Checks::Running,
                                ..
                            }
                        )
                    });
                if checks_running {
                    host.pr_poll_fast
                } else {
                    host.pr_poll_idle
                }
            }
            Err(_) => {
                consecutive_errors = consecutive_errors.saturating_add(1);
                let factor = 1u32 << consecutive_errors.min(4);
                let max_backoff = host.pr_poll_idle.saturating_mul(5);
                host.pr_poll_fast
                    .saturating_mul(factor)
                    .min(max_backoff.max(host.pr_poll_fast))
            }
        };

        tokio::select! {
            biased;
            () = host.detach_token.cancelled() => return,
            () = wake.notified() => {}
            () = tokio::time::sleep(delay) => {}
        }
    }
}

/// Whether Git's answer is the forge refusing the push: an HTTP 403.
fn refused(error: &anyhow::Error) -> bool {
    format!("{error:#}").contains("The requested URL returned error: 403")
}

#[cfg(test)]
mod push_tests {
    /// A push the forge refused is Git's HTTP 403, as jj-lib's push
    /// relays it; another failure is not.
    #[test]
    fn a_refused_push_is_the_forges_403() {
        let refused = anyhow::anyhow!(
            "Cannot push: Git process failed: External git program failed:\n\
             fatal: unable to access 'https://github.com/cfcosta/rust-dev-tools.nix.git/': \
             The requested URL returned error: 403"
        );
        assert!(super::refused(&refused));
        let gone = anyhow::anyhow!(
            "Cannot push: fatal: unable to access 'https://github.com/o/r.git/': \
             Could not resolve host: github.com"
        );
        assert!(!super::refused(&gone));
    }

    #[test]
    fn local_bookmark_allocation_avoids_collisions() {
        assert_eq!(super::allocate_local_bookmark("feat", &[]), "ship/feat");
        assert_eq!(
            super::allocate_local_bookmark("feat", &["ship/feat".into()]),
            "ship/feat-2"
        );
        assert_eq!(
            super::allocate_local_bookmark(
                "feat",
                &["ship/feat".into(), "ship/feat-2".into()]
            ),
            "ship/feat-3"
        );
    }
}

//! Multi-repository pull request shipping, live iteration on open PRs,
//! CI/review status syncing, and head-SHA-guarded merging (ADR 0023,
//! ADR 0077).
//!
//! Local `main` is never mutated by runs or landings: GitHub-backed
//! repositories replay onto `origin/<default-branch>` and push `heiko/*`
//! PR branches, while local-only repositories record `ship/*` bookmarks.

use std::collections::HashSet;

use heiko_ui_plugin::{
    forge::{Forge, MergeMethod, Opened},
    pr_draft::{PR_DRAFT, PrDraftCommit, PrDraftInput},
    registry::HostFuture,
    vcs::{RepositoryPort, ShipVcs},
};

pub(super) use super::shipping_coordinator::{
    OpenPr,
    RepoShipProgress,
    ShippedRecord,
};
use super::{
    run_table::DraftSnapshot,
    shipping_coordinator::{
        FinalizeOutcome,
        RestoredShipping,
        ShipOutcome,
        ShipRepoHandle,
        ShipRequest,
        ShipResumeState,
        ShippingCoordinator,
        ShippingPort,
        allocate_local_bookmark,
        map_checks,
        restore_from_record,
        sanitize_branch_tail,
    },
    *,
};
use crate::pull_request::{
    Checks,
    LocalBookmark,
    PrCommit,
    PrDraftEdit,
    PrState,
    PullRequest,
    RepoPullRequest,
    Revisions,
};

/// What a draft written for `repo` is bound to (ADR 0082): the run's head
/// there when it was written, which the tests it reports passed on.
fn draft_revisions(snapshot: &DraftSnapshot, repo: &str) -> Revisions {
    let head = snapshot.get(repo).cloned().flatten();
    Revisions {
        revision: head.clone(),
        tests_on: head,
        ..Revisions::default()
    }
}

/// SQLite plugin entry tag under which shipped PR sets and local
/// bookmarks are persisted across restarts (ADR 0077).
pub const SHIPPED_RECORD: &str = "heiko-shipped";

/// Dirty runs/workspaces awaiting a coalesced keep-pushing pass (issue #33).
#[derive(Default)]
pub(super) struct KeepPushDirty {
    pub(super) runs: HashSet<RunId>,
    pub(super) workspaces: HashSet<String>,
}

/// Thin [`ShippingPort`] adapter bridging [`Host`] into [`ShippingCoordinator`].
struct HostShippingPort<'a>(&'a Host);

impl ShippingPort for HostShippingPort<'_> {
    fn is_running(&self, run: &RunId) -> bool {
        self.0.is_running(run)
    }

    fn mounted_repos<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, anyhow::Result<Vec<ShipRepoHandle>>> {
        Box::pin(async move {
            let (_, mounted) = self.0.mounted_slots_of(run).await?;
            let mut handles = Vec::with_capacity(mounted.len());
            for slot in mounted {
                let repository = slot.repository().await?;
                let forge_repo = self.0.forge_of(&slot.name);
                handles.push(ShipRepoHandle {
                    repo_name: slot.name,
                    forge_repo,
                    vcs: Arc::new(RepositoryPort(repository)),
                });
            }
            Ok(handles)
        })
    }

    fn resolve_repo<'a>(
        &'a self,
        run: &'a RunId,
        repo_name: &'a str,
        forge_repo: &'a str,
    ) -> HostFuture<'a, anyhow::Result<ShipRepoHandle>> {
        Box::pin(async move {
            let slot =
                self.0.resolve_pr_slot(run, repo_name, forge_repo).await?;
            let repository = slot.repository().await?;
            let resolved_forge = self.0.forge_of(&slot.name);
            Ok(ShipRepoHandle {
                repo_name: slot.name,
                forge_repo: resolved_forge,
                vcs: Arc::new(RepositoryPort(repository)),
            })
        })
    }

    fn local_repo<'a>(
        &'a self,
        repo_name: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Option<Arc<dyn ShipVcs>>>> {
        Box::pin(async move {
            let Some(slot) = self.0.slot(repo_name) else {
                return Ok(None);
            };
            let repository = slot.repository().await?;
            Ok(Some(
                Arc::new(RepositoryPort(repository)) as Arc<dyn ShipVcs>
            ))
        })
    }

    fn workspace_of<'a>(
        &'a self,
        run: &'a RunId,
    ) -> HostFuture<'a, Option<String>> {
        Box::pin(async move {
            self.0.session(run, |s| s.workspace.clone()).or(self
                .0
                .workspace_of(run)
                .await
                .ok())
        })
    }

    fn forge(&self) -> Option<Arc<dyn Forge>> {
        self.0.forge()
    }

    fn forge_remote<'a>(
        &'a self,
        repo_name: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Remote>> {
        Box::pin(self.0.forge_remote(repo_name))
    }

    fn update_repo<'a>(
        &'a self,
        repo_name: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            let _ = self.0.update_repo(repo_name).await?;
            Ok(())
        })
    }

    fn persist_ship_progress<'a>(
        &'a self,
        run: &'a RunId,
        record: &'a ShippedRecord,
        draft_view: PullRequest,
        snapshot: DraftSnapshot,
        progress: Vec<RepoShipProgress>,
        local_bookmarks: Vec<LocalBookmark>,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            {
                let mut rt = self.0.run_table();
                let entry = rt.entry(run);
                entry.shipping.save_progress(
                    draft_view,
                    snapshot,
                    progress,
                    local_bookmarks,
                );
                entry.bump_shipping_epoch();
            }
            self.0.store_shipped(run, record).await?;
            self.0.emit_pr_update(run, record);
            Ok(())
        })
    }

    fn persist_open_record<'a>(
        &'a self,
        run: &'a RunId,
        record: &'a ShippedRecord,
        wake_watcher: bool,
        notify_stage: Option<&'a str>,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            {
                let mut rt = self.0.run_table();
                let entry = rt.entry(run);
                entry.shipping.update_open(record.prs.clone());
                entry.bump_shipping_epoch();
                if wake_watcher {
                    entry.pr_watch_wake.notify_one();
                }
            }
            self.0.store_shipped(run, record).await?;
            self.0.emit_pr_update(run, record);
            if let Some(stage) = notify_stage {
                let repo_names: Vec<String> =
                    record.prs.iter().map(|p| p.repo_name.clone()).collect();
                self.0
                    .notify_pr_stage(
                        run,
                        repo_names,
                        record.to_issue_prs(),
                        stage,
                    )
                    .await;
            }
            Ok(())
        })
    }

    fn persist_finalized_record<'a>(
        &'a self,
        run: &'a RunId,
        record: &'a ShippedRecord,
        prs_count: usize,
        touched_repos: Vec<String>,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            self.0.store_shipped(run, record).await?;
            self.0
                .record_ending(run, &Ending::Merged { prs: prs_count })
                .await?;
            {
                let mut rt = self.0.run_table();
                let entry = rt.entry(run);
                if !record.prs.is_empty() {
                    entry.shipping.mark_merged(record.prs.len());
                }
                entry.bump_shipping_epoch();
            }
            self.0.emit_pr_update(run, record);
            self.0.cleanup_shipped_workspaces(run).await;
            self.0
                .notify_pr_stage(
                    run,
                    touched_repos,
                    record.to_issue_prs(),
                    "merged",
                )
                .await;
            Ok(())
        })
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
                    revisions: draft_revisions(&draft_snapshot, &first.repo),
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
            let revisions = draft_revisions(&draft_snapshot, &item.repo_name);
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
                revisions,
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
            revisions: first.revisions,
            siblings,
            local_bookmarks,
        };
        self.run_table()
            .entry(run)
            .shipping
            .save_draft(draft.clone(), draft_snapshot);
        Ok(draft)
    }

    /// `run`'s newest commit in each repository it works in, by the
    /// repository's name (ADR 0082). A repository where it has no head
    /// is left out.
    pub async fn run_heads(
        &self,
        run: &RunId,
    ) -> anyhow::Result<std::collections::BTreeMap<String, String>> {
        let (_, mounted) = self.mounted_slots_of(run).await?;
        let mut heads = std::collections::BTreeMap::new();
        for slot in &mounted {
            if let Some(head) = slot.repository().await?.run_head(run).await? {
                heads.insert(slot.name.clone(), head);
            }
        }
        Ok(heads)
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

        let resume = {
            let rt = self.run_table();
            let entry = rt.get(run);
            if let Some((prog, locals)) =
                entry.and_then(|e| e.shipping.shipping_progress())
            {
                ShipResumeState {
                    resuming: true,
                    progress: prog.to_vec(),
                    local_bookmarks: locals.to_vec(),
                    saved_snapshot: entry
                        .and_then(|e| e.shipping.draft_snapshot())
                        .cloned()
                        .unwrap_or_default(),
                }
            } else {
                ShipResumeState {
                    resuming: false,
                    progress: Vec::new(),
                    local_bookmarks: draft.local_bookmarks.clone(),
                    saved_snapshot: entry
                        .and_then(|e| e.shipping.draft_snapshot())
                        .cloned()
                        .unwrap_or_default(),
                }
            }
        };

        let outcome = ShippingCoordinator::new(&HostShippingPort(self))
            .ship_pull_requests(
                run,
                ShipRequest {
                    draft,
                    title,
                    body,
                    as_draft,
                    keep_pushing,
                    reviewers,
                    sibling_edits,
                },
                resume,
            )
            .await?;

        match outcome {
            ShipOutcome::LocalOnly { record, .. } => {
                let shipped =
                    record.to_pull_request().unwrap_or_else(|| draft.clone());
                Ok((shipped, None))
            }
            ShipOutcome::Opened {
                record,
                first_opened,
                touched_repos,
            } => {
                self.store_shipped(run, &record).await?;
                {
                    let mut rt = self.run_table();
                    let entry = rt.entry(run);
                    entry.shipping.open(record.prs.clone());
                    entry.bump_shipping_epoch();
                }
                self.emit_pr_update(run, &record);
                let issue_prs = record.to_issue_prs();
                self.notify_pr_stage(run, touched_repos, issue_prs, "shipped")
                    .await;
                let shipped =
                    record.to_pull_request().expect("opened_prs is non-empty");
                Ok((shipped, first_opened))
            }
        }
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

        let Some(open_list) = self
            .run_table()
            .get(run)
            .and_then(|entry| entry.shipping.open_prs().map(ToOwned::to_owned))
        else {
            return Ok(false);
        };
        let local_bookmarks = self
            .latest_shipped(run)
            .await
            .map(|r| r.local_bookmarks)
            .unwrap_or_default();

        let outcome = ShippingCoordinator::new(&HostShippingPort(self))
            .push_later_commits(run, open_list, local_bookmarks)
            .await?;

        if !outcome.errors.is_empty() {
            let summary = outcome
                .errors
                .iter()
                .map(|(repo, msg)| format!("{repo}: {msg}"))
                .collect::<Vec<_>>()
                .join("; ");
            anyhow::bail!("Follow-up push failed for {summary}");
        }
        Ok(outcome.any_pushed)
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
        let (epoch, list) = {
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

        let polled = ShippingCoordinator::new(&HostShippingPort(self))
            .poll_pull_requests(list)
            .await?;
        let list = polled.open_list;
        let changed = polled.changed;
        let all_merged = polled.all_merged;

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
        let list = self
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

        let outcome = ShippingCoordinator::new(&HostShippingPort(self))
            .merge_pull_requests(run, list, local_bookmarks, method)
            .await?;

        if !outcome.all_merged {
            return Ok(0);
        }
        let count = outcome.open_list.len();
        let _ = self
            .finalize_merged_run_locked(run, outcome.open_list)
            .await?;
        Ok(count)
    }

    /// Finalizes a run whose PR set is fully merged. Returns `Ok(Some(count))`
    /// when the run was finalized and cleaned up, or `Ok(None)` when unshipped
    /// local work or an active turn kept the run non-finalized (issue #4).
    async fn finalize_merged_run_locked(
        &self,
        run: &RunId,
        list: Vec<OpenPr>,
    ) -> anyhow::Result<Option<usize>> {
        let local_bookmarks = self
            .latest_shipped(run)
            .await
            .map(|r| r.local_bookmarks)
            .unwrap_or_default();

        match ShippingCoordinator::new(&HostShippingPort(self))
            .finalize_merged_run(run, list, local_bookmarks)
            .await?
        {
            FinalizeOutcome::DeferredUnshipped(_) => Ok(None),
            FinalizeOutcome::Finalized { prs_count, .. } => Ok(Some(prs_count)),
        }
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
                match restore_from_record(&record) {
                    RestoredShipping::InProgress {
                        draft,
                        progress,
                        local_bookmarks,
                    } => {
                        rt.entry(&run_id).shipping.restore_progress(
                            *draft,
                            progress,
                            local_bookmarks,
                        );
                    }
                    RestoredShipping::Open(prs) => {
                        rt.entry(&run_id).shipping.restore_open(prs);
                    }
                    RestoredShipping::Merged | RestoredShipping::None => {}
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

#[cfg(test)]
mod push_tests {
    use super::super::shipping_coordinator::{
        allocate_local_bookmark,
        is_push_refused,
    };

    /// A push the forge refused is Git's HTTP 403, as jj-lib's push
    /// relays it; another failure is not.
    #[test]
    fn a_refused_push_is_the_forges_403() {
        let refused = anyhow::anyhow!(
            "Cannot push: Git process failed: External git program failed:\n\
             fatal: unable to access 'https://github.com/cfcosta/rust-dev-tools.nix.git/': \
             The requested URL returned error: 403"
        );
        assert!(is_push_refused(&refused));
        let gone = anyhow::anyhow!(
            "Cannot push: fatal: unable to access 'https://github.com/o/r.git/': \
             Could not resolve host: github.com"
        );
        assert!(!is_push_refused(&gone));
    }

    #[test]
    fn local_bookmark_allocation_avoids_collisions() {
        assert_eq!(allocate_local_bookmark("feat", &[]), "ship/feat");
        assert_eq!(
            allocate_local_bookmark("feat", &["ship/feat".into()]),
            "ship/feat-2"
        );
        assert_eq!(
            allocate_local_bookmark(
                "feat",
                &["ship/feat".into(), "ship/feat-2".into()]
            ),
            "ship/feat-3"
        );
    }
}

//! Multi-repository pull request shipping, live iteration on open PRs,
//! CI/review status syncing, and head-SHA-guarded merging (ADR 0023,
//! ADR 0077).
//!
//! Local `main` is never mutated by runs or landings: GitHub-backed
//! repositories replay onto `origin/<default-branch>` and push `heiko/*`
//! PR branches, while local-only repositories record `ship/*` bookmarks.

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
    vcs::After,
};

use super::*;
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
    pub(super) state: PrState,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ShippedRecord {
    pub(super) prs: Vec<OpenPr>,
    #[serde(default)]
    pub(super) local_bookmarks: Vec<LocalBookmark>,
    #[serde(default)]
    pub(super) merged: bool,
}

impl ShippedRecord {
    pub(super) fn to_pull_request(&self) -> Option<PullRequest> {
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
                draft: first.draft,
                keep_pushing: first.keep_pushing,
                state: state_of(first),
                siblings: rest
                    .iter()
                    .map(|pr| RepoPullRequest {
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
                        state: state_of(pr),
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

impl Host {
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
    /// repository conflicts), and prepares `ship/<issue-or-slug>` bookmarks
    /// for touched local-only repositories.
    pub async fn prepare_pull_request(
        &self,
        run: &RunId,
    ) -> anyhow::Result<PullRequest> {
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

        for (idx, slot) in mounted.iter().enumerate() {
            let repository = slot.repository().await?;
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
                let _ = repository.update(remote).await;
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
                local_bookmarks.push(LocalBookmark {
                    repo: slot.name.clone(),
                    bookmark: format!("ship/{tail}"),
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
                    .save_draft(draft.clone());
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
            state: PrState::Draft,
            siblings,
            local_bookmarks,
        };
        self.run_table()
            .entry(run)
            .shipping
            .save_draft(draft.clone());
        Ok(draft)
    }

    /// The draft written for `run`, if any.
    pub fn draft(&self, run: &RunId) -> Option<PullRequest> {
        self.run_table()
            .get(run)
            .and_then(|entry| entry.shipping.draft().cloned())
    }

    /// Ships all repositories in `draft` atomically (ADR 0077):
    /// 1. Replays and conflict-checks every GitHub repository before pushing
    ///    any branch.
    /// 2. Records `ship/<slug>` bookmarks in touched local-only repositories.
    /// 3. Pushes branches and opens pull requests on GitHub, cross-linking
    ///    sibling PRs when 2+ repositories are opened.
    /// 4. Persists [`ShippedRecord`] in SQLite and notifies `heiko-issues`.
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
        struct PlannedPush {
            repo_name: String,
            forge_repo: String,
            branch: String,
            base: String,
            title: String,
            body: String,
            summary: String,
            tests: Option<String>,
            commits: Vec<PrCommit>,
            repository: Arc<dyn Repository>,
            remote: Remote,
            copy: String,
            change: String,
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
            targets.push(next);
        }

        // Phase 1: replay and conflict-check every forge repo before pushing!
        let mut planned: Vec<PlannedPush> = Vec::with_capacity(targets.len());
        for target in targets {
            let slot = self
                .resolve_pr_slot(run, &target.repo_name, &target.repo)
                .await?;
            let repository = slot.repository().await?;
            let remote = self.forge_remote(&slot.name).await?;
            let replayed = repository.replay_run(run, None).await?;
            let last = replayed.commits.last();
            let copy =
                last.map(|commit| commit.copy.clone()).unwrap_or_default();
            let change = last
                .map(|commit| commit.change.change_id.clone())
                .unwrap_or_default();
            planned.push(PlannedPush {
                repo_name: slot.name.clone(),
                forge_repo: target.repo,
                branch: target.head,
                base: target.base,
                title: target.title,
                body: target.body,
                summary: target.summary,
                tests: target.tests,
                commits: target.commits,
                repository,
                remote,
                copy,
                change,
            });
        }

        // Phase 2: apply local bookmarks for local-only repos (never main!).
        let mut touched_repo_names: Vec<String> = Vec::new();
        for local in &draft.local_bookmarks {
            if let Some(slot) = self.slot(&local.repo) {
                let repository = slot.repository().await?;
                repository.keep_local_bookmark(run, &local.bookmark).await?;
                touched_repo_names.push(local.repo.clone());
            }
        }

        if planned.is_empty() {
            // Local-only shipping: record as completed and clean up workspaces.
            let record = ShippedRecord {
                prs: Vec::new(),
                local_bookmarks: draft.local_bookmarks.clone(),
                merged: true,
            };
            self.store_shipped(run, &record).await?;
            self.record_ending(
                run,
                &Ending::Merged {
                    prs: record.local_bookmarks.len(),
                },
            )
            .await?;
            self.cleanup_shipped_workspaces(run).await;
            self.notify_pr_stage(run, touched_repo_names, Vec::new(), "merged")
                .await;
            let shipped =
                record.to_pull_request().unwrap_or_else(|| draft.clone());
            return Ok((shipped, None));
        }

        // Phase 3: push branches and open PRs on the forge.
        let forge = self.forge().ok_or_else(no_forge)?;
        let mut opened_prs: Vec<OpenPr> = Vec::with_capacity(planned.len());
        let mut first_opened: Option<(Opened, String)> = None;

        for (idx, item) in planned.into_iter().enumerate() {
            let head = match item
                .repository
                .push_branch(item.remote, item.branch.clone(), None, item.copy)
                .await
            {
                Ok(head) => head,
                Err(error) => {
                    return Err(self
                        .explain_push(error, &item.forge_repo)
                        .await);
                }
            };
            let opened = forge
                .open_pull(OpenPull {
                    repo: item.forge_repo.clone(),
                    title: item.title.clone(),
                    body: item.body.clone(),
                    head: item.branch.clone(),
                    base: item.base.clone(),
                    draft: as_draft,
                    reviewers: reviewers.to_vec(),
                })
                .await?;
            if idx == 0 {
                first_opened = Some((opened.clone(), head.clone()));
            }
            touched_repo_names.push(item.repo_name.clone());
            opened_prs.push(OpenPr {
                repo_name: item.repo_name,
                forge_repo: item.forge_repo,
                branch: item.branch,
                base: item.base,
                title: item.title,
                body: item.body,
                summary: item.summary,
                tests: item.tests,
                commits: item.commits,
                draft: as_draft,
                keep_pushing,
                number: opened.number,
                url: opened.url.clone(),
                head,
                change: item.change,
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
            });
        }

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
            local_bookmarks: draft.local_bookmarks.clone(),
            merged: false,
        };
        self.store_shipped(run, &record).await?;
        self.run_table()
            .entry(run)
            .shipping
            .open(opened_prs);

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
    /// Returns whether any branch advanced.
    pub async fn push_later_commits(
        &self,
        run: &RunId,
    ) -> anyhow::Result<bool> {
        let Some(mut open_list) = self
            .run_table()
            .get(run)
            .and_then(|entry| entry.shipping.open_prs().map(ToOwned::to_owned))
        else {
            return Ok(false);
        };
        let mut any_pushed = false;
        for open in &mut open_list {
            if !open.keep_pushing || !open.state.is_live() {
                continue;
            }
            let slot = self
                .resolve_pr_slot(run, &open.repo_name, &open.forge_repo)
                .await?;
            let repository = slot.repository().await?;
            let remote = self.forge_remote(&slot.name).await?;
            let after = After {
                head: open.head.clone(),
                change_id: open.change.clone(),
            };
            let replayed = match repository
                .replay_run(run, Some(after.clone()))
                .await
            {
                Ok(replayed) => replayed,
                Err(_) => {
                    // An external commit on the PR branch (picked up by
                    // `refresh_pull_requests`) may not be in the local
                    // checkout yet; fetch from the remote and retry once.
                    let _ = self.update_repo(&slot.name).await;
                    repository.replay_run(run, Some(after)).await?
                }
            };
            let Some(last) = replayed.commits.last() else {
                continue;
            };
            let head = match repository
                .push_branch(
                    remote,
                    open.branch.clone(),
                    Some(open.head.clone()),
                    last.copy.clone(),
                )
                .await
            {
                Ok(head) => head,
                Err(error) => {
                    return Err(self
                        .explain_push(error, &open.forge_repo)
                        .await);
                }
            };
            open.head = head;
            open.change = last.change.change_id.clone();
            any_pushed = true;
        }
        if any_pushed {
            self.run_table()
                .entry(run)
                .shipping
                .update_open(open_list.clone());
            let local_bookmarks = self
                .latest_shipped(run)
                .await
                .map(|r| r.local_bookmarks)
                .unwrap_or_default();
            for local in &local_bookmarks {
                if let Some(slot) = self.slot(&local.repo)
                    && let Ok(repository) = slot.repository().await
                    && repository.has_run_commits(run).await.unwrap_or(false)
                {
                    let _ = repository
                        .keep_local_bookmark(run, &local.bookmark)
                        .await;
                }
            }
            let record = ShippedRecord {
                prs: open_list,
                local_bookmarks,
                merged: false,
            };
            let _ = self.store_shipped(run, &record).await;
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
    /// all open pull requests of `run`. If every PR in the set has merged
    /// on the forge, finalizes the run (`Ending::Merged`) and returns
    /// `Ok((Some(pr), Some(merged_count)))`.
    pub async fn refresh_pull_requests(
        &self,
        run: &RunId,
    ) -> anyhow::Result<(Option<PullRequest>, Option<usize>)> {
        let Some(mut list) = self
            .run_table()
            .get(run)
            .and_then(|entry| entry.shipping.open_prs().map(ToOwned::to_owned))
        else {
            return Ok((None, None));
        };
        let forge = self.forge().ok_or_else(no_forge)?;
        let mut changed = false;

        for pr in &mut list {
            if matches!(
                pr.state,
                PrState::Merged { .. } | PrState::Closed { .. }
            ) {
                continue;
            }
            let next_state =
                match forge.pull_status(&pr.forge_repo, pr.number).await {
                    Ok(status) => match status.state {
                        PullState::Merged => PrState::Merged {
                            number: pr.number,
                            url: pr.url.clone(),
                        },
                        PullState::Closed => PrState::Closed {
                            number: pr.number,
                            url: pr.url.clone(),
                        },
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
            if pr.state != next_state {
                pr.state = next_state;
                changed = true;
            }
        }

        let all_merged = !list.is_empty()
            && list
                .iter()
                .all(|pr| matches!(pr.state, PrState::Merged { .. }));
        if all_merged {
            let count = self.finalize_merged_run(run, list).await?;
            let view = self
                .latest_shipped(run)
                .await
                .and_then(|r| r.to_pull_request());
            return Ok((view, Some(count)));
        }

        if changed {
            self.run_table()
                .entry(run)
                .shipping
                .update_open(list.clone());
            let local_bookmarks = self
                .latest_shipped(run)
                .await
                .map(|r| r.local_bookmarks)
                .unwrap_or_default();
            let record = ShippedRecord {
                prs: list.clone(),
                local_bookmarks,
                merged: false,
            };
            let _ = self.store_shipped(run, &record).await;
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

        let local_bookmarks = self
            .latest_shipped(run)
            .await
            .map(|r| r.local_bookmarks)
            .unwrap_or_default();
        let record = ShippedRecord {
            prs: list,
            local_bookmarks,
            merged: false,
        };
        Ok((record.to_pull_request(), None))
    }

    /// Merges all non-merged pull requests in `run`'s set on the forge,
    /// guarded by each PR's expected `head` SHA, then fetches
    /// `origin/<default-branch>` in every touched repository, closes the
    /// run's workspaces, and marks the run [`Ending::Merged`] (ADR 0077).
    pub async fn merge_pull_requests(
        &self,
        run: &RunId,
        method: MergeMethod,
    ) -> anyhow::Result<usize> {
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
        let forge = self.forge().ok_or_else(no_forge)?;
        for pr in &mut list {
            if matches!(pr.state, PrState::Merged { .. }) {
                continue;
            }
            forge
                .merge_pull(&pr.forge_repo, pr.number, &pr.head, method)
                .await?;
            pr.state = PrState::Merged {
                number: pr.number,
                url: pr.url.clone(),
            };
        }
        self.finalize_merged_run(run, list).await
    }

    async fn finalize_merged_run(
        &self,
        run: &RunId,
        mut list: Vec<OpenPr>,
    ) -> anyhow::Result<usize> {
        for pr in &mut list {
            pr.state = PrState::Merged {
                number: pr.number,
                url: pr.url.clone(),
            };
        }
        let prs_count = list.len();
        let repo_names: Vec<String> =
            list.iter().map(|p| p.repo_name.clone()).collect();
        let local_bookmarks = self
            .latest_shipped(run)
            .await
            .map(|r| r.local_bookmarks)
            .unwrap_or_default();
        let record = ShippedRecord {
            prs: list,
            local_bookmarks,
            merged: true,
        };
        self.store_shipped(run, &record).await?;
        self.record_ending(
            run,
            &Ending::Merged {
                prs: prs_count.max(record.local_bookmarks.len()),
            },
        )
        .await?;
        self.run_table()
            .entry(run)
            .shipping
            .mark_merged(prs_count);

        // Fetch `origin/<default-branch>` in each merged repo so local
        // `main` advances cleanly from GitHub!
        for repo_name in &repo_names {
            let _ = self.update_repo(repo_name).await;
        }

        self.cleanup_shipped_workspaces(run).await;
        self.notify_pr_stage(run, repo_names, record.to_issue_prs(), "merged")
            .await;
        Ok(prs_count)
    }

    async fn cleanup_shipped_workspaces(&self, run: &RunId) {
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

    /// Restores open [`ShippedRecord`]s from SQLite into `self.prs` and
    /// returns all restored [`PullRequest`]s for the frontend.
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
                if !record.merged && !record.prs.is_empty() {
                    rt.entry(&run_id)
                        .shipping
                        .restore_open(record.prs.clone());
                }
                if let Some(pr) = record.to_pull_request() {
                    out.push((run_id, pr));
                }
            }
        }
        out
    }
}

/// Polls an opened pull request set's status on the forge and emits updates
/// to `out` until all checks finish or the PR set merges/closes.
pub(super) async fn watch_checks(
    host: Arc<Host>,
    run: RunId,
    out: super::driver::OutTx,
) {
    for _ in 0..120 {
        let Ok((maybe_pr, merged)) = host.refresh_pull_requests(&run).await
        else {
            return;
        };
        if let Some(pr) = &maybe_pr
            && out
                .send(super::driver::HostOut::Update(HostUpdate::PullRequest {
                    run: run.clone(),
                    pr: Box::new(pr.clone()),
                }))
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
        let still_running = maybe_pr.is_some_and(|pr| {
            pr.all_states().any(|(_, _, _, _, _, state)| {
                matches!(
                    state,
                    PrState::Opened {
                        checks: Checks::Running,
                        ..
                    }
                )
            })
        });
        if !still_running {
            return;
        }
        tokio::select! {
            biased;
            () = host.detach_token.cancelled() => return,
            () = tokio::time::sleep(std::time::Duration::from_secs(15)) => {}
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
}

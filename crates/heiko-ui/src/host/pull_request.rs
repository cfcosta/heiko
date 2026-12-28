//! Publication of one checkout. Mutations serialize per session. A slow
//! forge read can run in parallel and applies only to its original snapshot.

use heiko_ui_plugin::{
    agents::work::Stage,
    forge::{Forge, MergeMethod, PullState, PullStatus, RepositoryName},
    pr_draft::{PR_DRAFT, PrDraftInput},
    vcs::{MissingReplayBase, Newest, PreparedPush, Replayed},
};

use super::{
    publication::{
        Local,
        Proposal,
        Publication,
        Published,
        Submission,
        Tracked,
    },
    *,
};
use crate::pull_request::{Checks, PrCommit, PullRequest};

fn is_push_refused(error: &anyhow::Error) -> bool {
    format!("{error:#}").contains("The requested URL returned error: 403")
}

async fn deliver(
    vcs: &dyn Repository,
    forge: &dyn Forge,
    repo: &RepositoryName,
    push: PreparedPush,
) -> anyhow::Result<()> {
    let remote = forge.remote(repo).await?;
    match vcs.push_branch(remote, push).await {
        Err(error) if is_push_refused(&error) => {
            anyhow::bail!("{}", forge.push_refused(repo.as_str()).await)
        }
        outcome => outcome,
    }
}

async fn replay(
    vcs: &dyn Repository,
    forge: &dyn Forge,
    remote: &RepositoryName,
    run: &RunId,
) -> anyhow::Result<(String, Replayed)> {
    vcs.update(forge.remote(remote).await?).await.map_err(|e| {
        anyhow::anyhow!("Could not fetch upstream for {remote}: {e:#}")
    })?;
    let base = vcs.trunk_name().await?;
    anyhow::ensure!(
        vcs.has_upstream().await?,
        "Cannot open a pull request for {remote}: remote base branch `{base}` does not exist yet."
    );
    Ok((base, vcs.replay_run(run, None).await?))
}

async fn signed_target(
    vcs: &dyn Repository,
    proposal: &Proposal,
    mut replayed: Replayed,
    previous: Option<&Tracked>,
) -> anyhow::Result<Published> {
    let last = replayed
        .commits
        .pop()
        .ok_or_else(|| anyhow::anyhow!("No commits to publish"))?;
    let expected = previous.map(|p| p.head().to_owned());
    let push = vcs
        .prepare_push(proposal.branch.clone(), expected, last.copy)
        .await?;
    let ancestors = previous
        .into_iter()
        .flat_map(|p| p.published.stack().cloned())
        .chain(replayed.commits.into_iter().map(|c| c.change.commit_id))
        .collect();
    Ok(Published {
        ancestors,
        change: last.change.change_id,
        tip: last.change.commit_id,
        sha: push.commit,
    })
}

async fn uncommitted(
    vcs: &dyn Repository,
    run: &RunId,
) -> anyhow::Result<bool> {
    let workspace = run.storage_key();
    Ok(vcs.workspace_dir(&workspace).exists()
        && matches!(vcs.newest(run, &workspace).await?, Newest::Uncommitted))
}

async fn published_all(
    vcs: &dyn Repository,
    run: &RunId,
    pull: &Tracked,
) -> anyhow::Result<bool> {
    Ok(!uncommitted(vcs, run).await?
        && vcs.run_head(run).await?.as_ref() == Some(&pull.published.tip))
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
        run: RunId,
        turns: &heiko_ui_plugin::TurnHooks,
    ) {
        let dirty = self.keep_push_dirty.clone();
        let wanted = self.keep_push_wanted.clone();
        turns.on_commit(move |_| {
            dirty.lock().expect("not poisoned").insert(run.clone());
            wanted.notify_one();
        });
    }

    /// Enqueues `run` for a coalesced keep-pushing pass (issue #33).
    pub(super) fn notify_keep_push(&self, run: &RunId) {
        self.keep_push_dirty
            .lock()
            .expect("not poisoned")
            .insert(run.clone());
        self.keep_push_wanted.notify_one();
    }

    /// Per-run async lock serializing ship, follow-up push, merge, and
    /// status-refresh writes (issue #50).
    fn shipping_lock(&self, run: &RunId) -> Arc<tokio::sync::Mutex<()>> {
        self.run_table().entry(run).shipping_lock.clone()
    }

    /// The head of this change, when it has one.
    pub async fn run_heads(
        &self,
        run: &RunId,
    ) -> anyhow::Result<std::collections::BTreeMap<String, String>> {
        let slot = self.checkout_for(run).await?;
        let head = self.repository(&slot).await?.run_head(run).await?;
        Ok(head
            .into_iter()
            .map(|head| (slot.name.clone(), head))
            .collect())
    }

    fn publication(&self, run: &RunId) -> Option<Arc<Publication>> {
        self.run_table().get(run)?.publication.clone()
    }

    async fn checkpoint(
        &self,
        run: &RunId,
        state: Publication,
    ) -> anyhow::Result<()> {
        self.store
            .set_publication(&run.0, &serde_json::to_string(&state)?)
            .await?;
        self.run_table().entry(run).publication = Some(Arc::new(state));
        Ok(())
    }

    async fn report(
        &self,
        run: &RunId,
        state: Publication,
        stage: Option<Stage>,
    ) -> anyhow::Result<PullRequest> {
        let view = state.view();
        let finished = state.ending().is_some();
        let issue = match &state {
            Publication::Merged(p) => Some(p.issue()),
            _ => state.tracked().map(Tracked::issue),
        };
        self.checkpoint(run, state).await?;
        let _ = self.pr_update_tx.send((run.clone(), view.clone()));
        if finished {
            let local = self.run_table().entry(run).session.take();
            if let Some(local) = local {
                self.workspace_closed(&local.workspace).await;
            }
        }
        if let Some(stage) = stage {
            self.notify_pr_stage(
                run,
                vec![view.repo_name.clone()],
                issue.into_iter().collect(),
                stage,
            )
            .await;
        }
        Ok(view)
    }

    /// A startup scan may overlap a new write. Never replace a newer snapshot.
    pub async fn restore_shipped_pull_requests(
        &self,
    ) -> anyhow::Result<Vec<(RunId, PullRequest)>> {
        let latest = self
            .store
            .publications()
            .await?
            .into_iter()
            .map(|(id, raw)| {
                let record = Publication::decode(&id, &raw)?;
                Ok((RunId(id.into()), record))
            })
            .collect::<anyhow::Result<Vec<_>>>()?;
        let mut table = self.run_table();
        Ok(latest
            .into_iter()
            .map(|(run, state)| {
                let publication = table
                    .entry(&run)
                    .publication
                    .get_or_insert_with(|| Arc::new(state));
                (run, publication.view())
            })
            .collect())
    }

    async fn source_for(
        &self,
        run: &RunId,
        repo: &RepositoryName,
    ) -> anyhow::Result<Arc<dyn Repository>> {
        let slot = self.checkout_for(run).await?;
        anyhow::ensure!(
            slot.source.forge() == Some(repo),
            "The checkout no longer points at {repo}"
        );
        self.repository(&slot).await
    }

    pub fn draft(&self, run: &RunId) -> Option<PullRequest> {
        self.publication(run)?.draft()
    }

    pub fn keeps_pushing(&self, run: &RunId) -> bool {
        self.publication(run)
            .is_some_and(|state| match state.as_ref() {
                Publication::Tracked(p)
                | Publication::Updating { previous: p, .. } => {
                    p.proposal.keep_pushing && p.live()
                }
                _ => false,
            })
    }

    pub(super) fn open_pr_count(&self, slot: &Listed) -> u32 {
        let Some(repo) = slot.source.forge() else {
            return 0;
        };
        self.run_table()
            .iter()
            .filter_map(|(_, entry)| entry.publication.as_deref()?.tracked())
            .filter(|pull| &pull.proposal.repo == repo && pull.live())
            .count() as u32
    }

    pub async fn prepare_pull_request(
        &self,
        run: &RunId,
    ) -> anyhow::Result<PullRequest> {
        let lock = self.shipping_lock(run);
        let _guard = lock.lock().await;
        let _claim = self.claim_open(run).await?;
        let slot = self.checkout_for(run).await?;
        let record = self
            .store
            .run(&run.0)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Unknown session {run}"))?;
        if let Some(raw) = &record.publication {
            let previous = Publication::decode(&run.0, raw)?;
            let mut table = self.run_table();
            table
                .entry(run)
                .publication
                .get_or_insert_with(|| Arc::new(previous));
        }
        let branch = match self.publication(run).as_deref() {
            Some(p @ (Publication::Pushing(_) | Publication::Opening(_))) => {
                return Ok(p.view());
            }
            Some(Publication::Tracked(p)) if p.state() == PullState::Merged => {
                format!("heiko/{}-{}", run.storage_key(), p.number())
            }
            Some(Publication::Prepared(p)) => p.branch.clone(),
            None | Some(Publication::Local(_)) => {
                format!("heiko/{}", run.storage_key())
            }
            _ => anyhow::bail!("This change already has a pull request"),
        };

        let repository = self.repository(&slot).await?;
        let revision = repository.run_head(run).await?.ok_or_else(|| {
            anyhow::anyhow!("{} has no shippable commits", slot.name)
        })?;
        let view =
            stored_view(&self.store, &record).await?.ok_or_else(|| {
                anyhow::anyhow!("Missing session origin for {run}")
            })?;
        let prompt = view
            .items
            .iter()
            .find_map(|item| match item {
                crate::view::Item::User(text) => Some(text.clone()),
                _ => None,
            })
            .unwrap_or_default();
        let answer = view.last_text().unwrap_or_default().to_owned();
        let turns = view.turn;
        let run_title = self.title_of(run).await?;
        let issue_head = self.issue_head_of(run).await?;
        let issue_title = issue_head
            .as_ref()
            .map(|h| h.title.clone())
            .filter(|t| !t.trim().is_empty());
        let proposal = if let Some(remote) = slot.source.forge() {
            let forge = self.forge().ok_or_else(no_forge)?;
            let (base, replayed) =
                replay(repository.as_ref(), forge.as_ref(), remote, run)
                    .await?;
            let issue_id = issue_head.as_ref().map(|h| h.id.clone());
            let commits: Vec<_> = replayed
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
                .collect();
            let repo = remote.to_string();
            let closes = issue_head
                .iter()
                .flat_map(|head| &head.github_issues)
                .filter(|gh| gh.repo == repo)
                .map(|gh| format!("{}#{}", gh.repo, gh.number))
                .collect();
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

            let composed = drafter
                .draft(PrDraftInput {
                    repo: repo.clone(),
                    base: base.clone(),
                    run_id: run.0.to_string(),
                    run_title,
                    prompt,
                    answer,
                    turns,
                    changed: replayed.changed,
                    commits: commits.clone(),
                    issue_id,
                    issue_title,
                    closes,
                })
                .await?;

            Publication::Prepared(Proposal {
                label: slot.name,
                repo: remote.clone(),
                branch,
                base,
                onto: replayed.onto,
                revision,
                title: composed.title,
                body: composed.body,
                summary: composed.summary,
                tests: composed.tests,
                draft: composed.draft,
                keep_pushing: composed.keep_pushing,
                commits,
            })
        } else {
            anyhow::ensure!(
                repository.has_run_commits(run).await?,
                "{} has no shippable commits",
                slot.name
            );
            Publication::Local(Local {
                label: slot.name,
                revision,
                bookmark: format!("ship/{}", run.storage_key()),
                title: issue_title.unwrap_or(run_title),
                body: answer,
            })
        };
        let view = proposal.view();
        self.checkpoint(run, proposal).await?;
        Ok(view)
    }

    /// Retry the saved submission exactly. Only a fresh proposal can take edits.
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
    ) -> anyhow::Result<PullRequest> {
        let lock = self.shipping_lock(run);
        let _guard = lock.lock().await;
        let claim = self.claim_open(run).await?;
        let current = self.publication(run).ok_or_else(|| {
            anyhow::anyhow!("No review was prepared for {run}")
        })?;
        let plan = match current.as_ref() {
            Publication::Pushing(job) => {
                return self.push_submission(&claim, job.clone()).await;
            }
            Publication::Opening(job) => {
                return self.open_submission(&claim, job.clone(), true).await;
            }
            Publication::Local(local) => {
                let slot = self.checkout_for(run).await?;
                anyhow::ensure!(
                    slot.source.forge().is_none(),
                    "The checkout is no longer local"
                );
                let vcs = self.repository(&slot).await?;
                anyhow::ensure!(
                    draft.revisions.revision.as_ref() == Some(&local.revision)
                        && vcs.run_head(run).await?.as_ref()
                            == Some(&local.revision),
                    "The session changed. Prepare the bookmark again."
                );
                anyhow::ensure!(
                    !uncommitted(vcs.as_ref(), run).await?,
                    "{run} has uncommitted local edits"
                );
                let target = vcs
                    .keep_local_bookmark_cas(run, &local.bookmark, None)
                    .await?;
                anyhow::ensure!(
                    target.as_ref() == Some(&local.revision),
                    "Could not record the reviewed revision"
                );
                return self
                    .report(
                        run,
                        Publication::Bookmarked(local.clone()),
                        Some(Stage::Merged),
                    )
                    .await;
            }
            Publication::Prepared(plan) => plan,
            _ => anyhow::bail!("The change has already been published"),
        };
        let vcs = self.source_for(run, &plan.repo).await?;
        anyhow::ensure!(
            !uncommitted(vcs.as_ref(), run).await?,
            "{run} has uncommitted local edits"
        );
        let forge = self.forge().ok_or_else(no_forge)?;
        let (base, replayed) =
            replay(vcs.as_ref(), forge.as_ref(), &plan.repo, run).await?;
        anyhow::ensure!(
            draft.revisions.revision.as_ref() == Some(&plan.revision)
                && replayed
                    .commits
                    .last()
                    .is_some_and(|c| c.change.commit_id == plan.revision)
                && plan.base == base
                && replayed.onto == plan.onto,
            "The change or base changed since review. Prepare the pull request again."
        );
        let proposal = Proposal {
            title: title.to_owned(),
            body: body.to_owned(),
            draft: as_draft,
            keep_pushing,
            ..plan.clone()
        };
        let target =
            signed_target(vcs.as_ref(), &proposal, replayed, None).await?;
        let job = Submission {
            target,
            proposal,
            reviewers: reviewers.to_vec(),
        };
        self.checkpoint(run, Publication::Pushing(job.clone()))
            .await?;
        self.push_submission(&claim, job).await
    }

    async fn push_submission(
        &self,
        claim: &Claim,
        job: Submission,
    ) -> anyhow::Result<PullRequest> {
        let run = &claim.run;
        let vcs = self.source_for(run, &job.proposal.repo).await?;
        let forge = self.forge().ok_or_else(no_forge)?;
        deliver(
            vcs.as_ref(),
            forge.as_ref(),
            &job.proposal.repo,
            job.target.push(&job.proposal, None),
        )
        .await?;
        self.checkpoint(run, Publication::Opening(job.clone()))
            .await?;
        self.open_submission(claim, job, false).await
    }

    async fn open_submission(
        &self,
        claim: &Claim,
        job: Submission,
        recover: bool,
    ) -> anyhow::Result<PullRequest> {
        let run = &claim.run;
        let forge = self.forge().ok_or_else(no_forge)?;
        let request = job.request();
        let existing = if recover {
            forge.find_pull(&request).await?
        } else {
            None
        };
        let tracked = if let Some(opened) = existing {
            let status = forge
                .pull_status(&request.repo, opened.number.get())
                .await?;
            anyhow::ensure!(
                status.head_sha == request.expected_head,
                "Branch moved after the push. Review the pull request before continuing."
            );
            let mut tracked = job.opened(opened);
            tracked.observe(status);
            tracked
        } else {
            let opened = forge.open_pull(request).await?;
            job.opened(opened)
        };
        if tracked.state() == PullState::Merged {
            return self
                .finish_review(claim, tracked)
                .await
                .map(|(view, _)| view);
        }
        self.report(run, Publication::Tracked(tracked), Some(Stage::Shipped))
            .await
    }

    async fn prepare_update(
        &self,
        run: &RunId,
        vcs: &dyn Repository,
        pull: &Tracked,
    ) -> anyhow::Result<Option<Published>> {
        let replayed = match vcs.replay_run(run, Some(pull.after())).await {
            Err(error) if error.is::<MissingReplayBase>() => {
                let slot = self.checkout_for(run).await?;
                self.update_listed(&slot).await?;
                vcs.replay_run(run, Some(pull.after())).await?
            }
            result => result?,
        };
        if replayed.commits.is_empty() {
            return Ok(None);
        }
        signed_target(vcs, &pull.proposal, replayed, Some(pull))
            .await
            .map(Some)
    }

    pub async fn push_later_commits(
        &self,
        run: &RunId,
    ) -> anyhow::Result<bool> {
        let lock = self.shipping_lock(run);
        let _guard = lock.lock().await;
        let state = self.publication(run);
        let (mut pull, pending) = match state.as_deref() {
            Some(Publication::Tracked(p))
                if p.live() && p.proposal.keep_pushing =>
            {
                (p.clone(), None)
            }
            Some(Publication::Updating { previous, next }) => {
                (previous.clone(), Some(next.clone()))
            }
            _ => return Ok(false),
        };
        let vcs = self.source_for(run, &pull.proposal.repo).await?;
        let target = if let Some(target) = pending {
            target
        } else {
            match self.prepare_update(run, vcs.as_ref(), &pull).await {
                Ok(None) => {
                    if pull.push_error.take().is_some() {
                        self.report(run, Publication::Tracked(pull), None)
                            .await?;
                    }
                    return Ok(false);
                }
                Ok(Some(target)) => {
                    self.checkpoint(
                        run,
                        Publication::Updating {
                            previous: pull.clone(),
                            next: target.clone(),
                        },
                    )
                    .await?;
                    target
                }
                Err(error) => {
                    pull.push_error = Some(format!("{error:#}"));
                    self.report(run, Publication::Tracked(pull), None).await?;
                    return Err(error);
                }
            }
        };
        let forge = self.forge().ok_or_else(no_forge)?;
        let push = target.push(&pull.proposal, Some(pull.head().to_owned()));
        if let Err(error) =
            deliver(vcs.as_ref(), forge.as_ref(), &pull.proposal.repo, push)
                .await
        {
            pull.push_error = Some(format!("{error:#}"));
            self.report(
                run,
                Publication::Updating {
                    previous: pull,
                    next: target,
                },
                None,
            )
            .await?;
            return Err(error);
        }
        pull.advance(target);
        self.report(run, Publication::Tracked(pull), Some(Stage::Updated))
            .await?;
        self.run_table().entry(run).pr_watch_wake.notify_one();
        Ok(true)
    }

    async fn status(&self, pull: &Tracked) -> anyhow::Result<PullStatus> {
        self.forge()
            .ok_or_else(no_forge)?
            .pull_status(pull.proposal.repo.as_str(), pull.number())
            .await
    }

    pub async fn refresh_pull_requests(
        &self,
        run: &RunId,
    ) -> anyhow::Result<(Option<PullRequest>, Option<usize>)> {
        let Some(snapshot) = self.publication(run) else {
            return Ok((None, None));
        };
        let Some(pull) = snapshot.tracked() else {
            return Ok((None, None));
        };
        let observed = self.status(pull).await;
        let lock = self.shipping_lock(run);
        let _guard = lock.lock().await;
        let current = self.publication(run);
        if !current
            .as_ref()
            .is_some_and(|state| Arc::ptr_eq(state, &snapshot))
        {
            return Ok((current.map(|state| state.view()), None));
        }
        let status = observed?;
        let mut pull = pull.clone();
        let pending = if let Publication::Updating { next, .. } =
            snapshot.as_ref()
        {
            if status.head_sha == next.sha {
                pull.advance(next.clone());
                None
            } else if status.head_sha == pull.head()
                && matches!(status.state, PullState::Open | PullState::Draft)
            {
                Some(next.clone())
            } else {
                None
            }
        } else {
            None
        };
        pull.observe(status);
        if pull.state() == PullState::Merged {
            let Some(claim) = self.try_claim(run) else {
                return Ok((Some(snapshot.view()), None));
            };
            let (view, closed) = self.finish_review(&claim, pull).await?;
            return Ok((Some(view), closed));
        }
        let state = match pending {
            Some(next) => Publication::Updating {
                previous: pull,
                next,
            },
            None => Publication::Tracked(pull),
        };
        let view = state.view();
        if view == snapshot.view() {
            self.checkpoint(run, state).await?;
            return Ok((Some(view), None));
        }
        Ok((
            Some(self.report(run, state, Some(Stage::Updated)).await?),
            None,
        ))
    }

    pub async fn merge_pull_requests(
        &self,
        run: &RunId,
        method: MergeMethod,
    ) -> anyhow::Result<usize> {
        let lock = self.shipping_lock(run);
        let _guard = lock.lock().await;
        let claim = self.claim_open(run).await?;
        let state = self.publication(run);
        let Some(Publication::Tracked(pull) | Publication::Merging(pull)) =
            state.as_deref()
        else {
            anyhow::bail!("No pull request is ready to merge for {run}");
        };
        anyhow::ensure!(
            pull.state() == PullState::Open,
            "The pull request is closed or still a draft"
        );
        let vcs = self.source_for(run, &pull.proposal.repo).await?;
        anyhow::ensure!(
            published_all(vcs.as_ref(), run, pull).await?,
            "Push the local changes before merging {run}"
        );
        let mut pull = pull.clone();
        let status = self.status(&pull).await?;
        if status.state == PullState::Merged {
            pull.observe(status);
            return self.confirm_merge(&claim, pull).await;
        }
        anyhow::ensure!(
            status.head_sha == pull.head(),
            "The review head changed. Refresh before merging."
        );
        pull.observe(status);
        let ready = Publication::Tracked(pull.clone());
        if !ready.view().ready_to_merge() {
            self.report(run, ready, Some(Stage::Updated)).await?;
            anyhow::bail!("Pull request is not ready to merge");
        }
        let forge = self.forge().ok_or_else(no_forge)?;
        self.checkpoint(run, Publication::Merging(pull.clone()))
            .await?;
        let reply = forge
            .merge_pull(
                pull.proposal.repo.as_str(),
                pull.number(),
                pull.head(),
                method,
            )
            .await;
        // A lost response can have succeeded. The intent stays durable if
        // the confirming read fails as well.
        let status = self.status(&pull).await?;
        pull.observe(status);
        if pull.state() != PullState::Merged {
            self.report(run, Publication::Tracked(pull), Some(Stage::Updated))
                .await?;
            reply?;
            anyhow::bail!(
                "The forge has not confirmed the merge. Refresh before retrying."
            );
        }
        self.confirm_merge(&claim, pull).await
    }

    async fn confirm_merge(
        &self,
        claim: &Claim,
        pull: Tracked,
    ) -> anyhow::Result<usize> {
        let (_, closed) = self.finish_review(claim, pull).await?;
        closed.ok_or_else(|| {
            anyhow::anyhow!(
                "The pull request merged but local work still remains"
            )
        })
    }

    async fn finish_review(
        &self,
        claim: &Claim,
        pull: Tracked,
    ) -> anyhow::Result<(PullRequest, Option<usize>)> {
        let run = &claim.run;
        let slot = self.checkout_for(run).await?;
        let vcs = self.repository(&slot).await?;
        let complete = published_all(vcs.as_ref(), run, &pull).await?;
        let (state, stage) = if complete {
            (Publication::Merged(pull), Stage::Merged)
        } else {
            (Publication::Tracked(pull), Stage::Updated)
        };
        let view = self.report(run, state, Some(stage)).await?;
        // The remote result and any unpushed files survive a fetch outage.
        if let Err(error) = self.update_listed(&slot).await {
            eprintln!(
                "Could not refresh {} after merging: {error:#}",
                slot.name
            );
        }
        Ok((view, complete.then_some(1)))
    }
}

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
        if entry
            .publication
            .as_deref()
            .and_then(Publication::tracked)
            .is_none()
        {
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
    use super::is_push_refused;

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
}

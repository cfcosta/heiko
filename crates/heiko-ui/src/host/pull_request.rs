//! Publication of one checkout. Mutations serialize per session. A slow
//! forge read can run in parallel and applies only to its original snapshot.

use heiko_ui_plugin::{
    agents::work::PublishedChange,
    forge::{MergeMethod, PullState, PullStatus, RepositoryName},
    points::{IssuePr, IssuePrState},
    pr_draft::{PR_DRAFT, PrDraftInput},
    vcs::{MissingReplayBase, PreparedPush, Replayed, local_bookmark},
};

use super::{
    agent_pull::Publisher,
    publication::{Publication, Published, Submission, Tracked},
    *,
};
use crate::pull_request::{
    ChangeReview,
    Checks,
    DraftId,
    Local,
    MergeTarget,
    PrState,
    Proposal,
    Publish,
};

/// The tracker sees exactly the persisted state shown by the clients.
/// Preparing a draft or retrying a push cannot close an issue.
fn published_change(view: &ChangeReview) -> Option<PublishedChange> {
    let change = match view {
        ChangeReview::Bookmarked(l) => PublishedChange::Bookmark {
            repo: l.label.clone(),
            bookmark: l.bookmark.clone(),
        },
        ChangeReview::Pull(p) => {
            let state = match p.state {
                PrState::Open {
                    draft: true,
                    checks,
                    review,
                    ..
                } => IssuePrState::Draft { checks, review },
                PrState::Open {
                    draft: false,
                    checks,
                    review,
                    ..
                } => IssuePrState::Open { checks, review },
                PrState::Closed => IssuePrState::Closed,
                PrState::Merged => IssuePrState::Merged,
                PrState::FollowUp => IssuePrState::FollowUp,
            };
            PublishedChange::Pull {
                pr: IssuePr {
                    repo: p.proposal.repo.clone(),
                    pull: p.pull.clone(),
                    state,
                },
            }
        }
        ChangeReview::Local(_)
        | ChangeReview::Draft(_)
        | ChangeReview::Publishing(_) => return None,
    };
    Some(change)
}

fn is_push_refused(error: &anyhow::Error) -> bool {
    format!("{error:#}").contains("The requested URL returned error: 403")
}

async fn replay(
    vcs: &dyn Repository,
    source: &CloneTarget,
    run: &RunId,
) -> anyhow::Result<(String, Replayed)> {
    let remote = &source.remote;
    vcs.update(source.forge.remote(remote).await?)
        .await
        .map_err(|e| {
            anyhow::anyhow!("Could not fetch upstream for {remote}: {e:#}")
        })?;
    let base = vcs.trunk_name().await?;
    anyhow::ensure!(
        vcs.has_upstream().await?,
        "Cannot open a pull request for {remote}: remote base branch `{base}` does not exist yet."
    );
    let replayed = vcs
        .replay_run(run, None)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Nothing to publish in {run}"))?;
    Ok((base, replayed))
}

async fn signed_target(
    vcs: &dyn Repository,
    proposal: &Proposal,
    replayed: Replayed,
    previous: Option<&Tracked>,
) -> anyhow::Result<Published> {
    let expected = previous.map(|p| p.head().to_owned());
    let push = vcs
        .prepare_push(proposal.branch.clone(), expected, replayed.copy)
        .await?;
    Ok(Published {
        source: replayed.source,
        push,
    })
}

async fn published_all(
    vcs: &dyn Repository,
    run: &RunId,
    pull: &Tracked,
) -> anyhow::Result<bool> {
    Ok(!vcs.has_local_edits(run).await?
        && vcs.run_head(run).await?.as_ref()
            == Some(&pull.published.source.tip))
}

impl CloneTarget {
    async fn status(&self, pull: &Tracked) -> anyhow::Result<PullStatus> {
        self.forge
            .pull_status(self.remote.as_str(), pull.number(), None)
            .await
    }
}

impl Host {
    async fn deliver(
        &self,
        by: Publisher<'_>,
        vcs: &dyn Repository,
        source: &CloneTarget,
        push: PreparedPush,
    ) -> anyhow::Result<()> {
        let remote = source.forge.remote(&source.remote).await?;
        by.check(self, source)?;
        match vcs.push_branch(remote, push).await {
            Err(error) if is_push_refused(&error) => {
                anyhow::bail!(
                    "{}",
                    source.forge.push_refused(source.remote.as_str()).await
                )
            }
            outcome => outcome,
        }
    }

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
    pub async fn revision(
        &self,
        run: &RunId,
    ) -> anyhow::Result<Option<String>> {
        let slot = self.checkout_for(run).await?;
        self.repository(&slot).await?.run_head(run).await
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
    ) -> anyhow::Result<ChangeReview> {
        let view = state.view();
        let finished = state.ending().is_some();
        self.checkpoint(run, state).await?;
        self.review_changed(run);
        if finished {
            let local = self.run_table().entry(run).session.take();
            if let Some(local) = local {
                self.workspace_closed(&local.workspace).await;
            }
        }
        if let Some(change) = published_change(&view) {
            self.record_publication(run, change).await;
        }
        Ok(view)
    }

    /// A startup scan may overlap a new write. Never replace a newer snapshot.
    pub async fn restore_reviews(
        &self,
    ) -> anyhow::Result<Vec<(RunId, ChangeReview)>> {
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
        let restored = {
            let mut table = self.run_table();
            latest
                .into_iter()
                .map(|(run, state)| {
                    let publication = table
                        .entry(&run)
                        .publication
                        .get_or_insert_with(|| Arc::new(state));
                    (run, publication.view())
                })
                .collect::<Vec<_>>()
        };
        // A crash can separate the session write from its tracker receipt.
        // Restore outstanding work before interpreting any completion. A live
        // edit owns the same lock and its newer snapshot always wins.
        for (run, review) in restored
            .iter()
            .filter(|(_, v)| v.ending().is_none())
            .chain(restored.iter().filter(|(_, v)| v.ending().is_some()))
        {
            let Some(change) = published_change(review) else {
                continue;
            };
            let lock = self.shipping_lock(run);
            let _guard = lock.lock().await;
            if self.review(run).as_ref() == Some(review) {
                self.record_publication(run, change).await;
            }
        }
        Ok(restored)
    }

    async fn source_for(
        &self,
        run: &RunId,
        repo: &RepositoryName,
    ) -> anyhow::Result<(Listed, CloneTarget)> {
        let slot = self.checkout_for(run).await?;
        let target = self.clone_target(&slot)?;
        anyhow::ensure!(
            &target.remote == repo,
            "The checkout no longer points at {repo}"
        );
        Ok((slot, target))
    }

    pub(super) fn review_changed(&self, run: &RunId) {
        let _ = self.events.send(SessionEvent::Review(run.clone()));
    }

    pub fn review(&self, run: &RunId) -> Option<ChangeReview> {
        self.publication(run).map(|state| state.view())
    }

    pub(super) fn has_review(&self, run: &RunId) -> bool {
        self.publication(run).is_some()
    }

    pub fn keeps_pushing(&self, run: &RunId) -> bool {
        self.publication(run)
            .as_deref()
            .and_then(Publication::update_target)
            .is_some_and(|(pull, _)| pull.proposal.keep_pushing)
    }

    pub(super) fn open_pr_count(&self, slot: &Listed) -> u32 {
        let Some(repo) = slot.source.forge() else {
            return 0;
        };
        self.run_table()
            .iter()
            .filter_map(|(_, entry)| entry.publication.as_deref()?.tracked())
            .filter(|pull| {
                pull.proposal.label == slot.name
                    && &pull.proposal.repo == repo
                    && pull.live()
            })
            .count() as u32
    }

    pub async fn prepare_review(
        &self,
        run: &RunId,
    ) -> anyhow::Result<ChangeReview> {
        self.prepare_for(run, Publisher::Person).await
    }

    pub(super) async fn prepare_for(
        &self,
        run: &RunId,
        by: Publisher<'_>,
    ) -> anyhow::Result<ChangeReview> {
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
            Some(Publication::Pushing(_) | Publication::Opening(_)) => {
                anyhow::bail!(
                    "Resume the saved submission before preparing another review"
                )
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
        let view = stored_view(&self.store, &record).await?;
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
        let proposal = if let RepoSource::Clone(origin) = &slot.source {
            let source = self.clone_target(&slot)?;
            by.check(self, &source)?;
            let (base, replayed) =
                replay(repository.as_ref(), &source, run).await?;
            let issue_id = issue_head.as_ref().map(|h| h.id.clone());
            let commits = replayed.commits;
            let repo = source.remote.to_string();
            let closes = issue_head
                .iter()
                .flat_map(|head| &head.github_issues)
                .filter(|gh| origin.github().is_some() && gh.repo == repo)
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

            by.check(self, &source)?;
            Publication::Prepared(Proposal {
                id: DraftId::fresh(),
                label: slot.name,
                repo: source.remote,
                branch,
                base,
                onto: replayed.onto,
                revision: replayed.source.tip,
                title: composed.title,
                body: composed.body,
                summary: composed.summary,
                tests: composed.tests,
                draft: composed.draft,
                keep_pushing: view.owner == OwnerId::Personal
                    && composed.keep_pushing,
                commits,
            })
        } else {
            let revision =
                repository.change_tip(run).await?.ok_or_else(|| {
                    anyhow::anyhow!("{} has no shippable commits", slot.name)
                })?;
            Publication::Local(Local {
                id: DraftId::fresh(),
                label: slot.name,
                revision,
                bookmark: local_bookmark(run),
                title: issue_title.unwrap_or(run_title),
                body: answer,
            })
        };
        let review = self.report(run, proposal).await?;
        // A restored session can be reviewed before its first new commit.
        self.notify_keep_push(run);
        Ok(review)
    }

    /// Retry the saved submission exactly. Only a fresh proposal can take edits.
    pub async fn publish(
        &self,
        run: &RunId,
        request: Publish,
    ) -> anyhow::Result<ChangeReview> {
        self.publish_for(run, request, Publisher::Person).await
    }

    pub(super) async fn publish_for(
        &self,
        run: &RunId,
        request: Publish,
        by: Publisher<'_>,
    ) -> anyhow::Result<ChangeReview> {
        let lock = self.shipping_lock(run);
        let _guard = lock.lock().await;
        let claim = self.claim_open(run).await?;
        let current = self.publication(run).ok_or_else(|| {
            anyhow::anyhow!("No review was prepared for {run}")
        })?;
        let (plan, edits) = match (current.as_ref(), request) {
            (state, Publish::Update { id, head, revision }) => {
                let (pull, pending) =
                    state.update_target().ok_or_else(|| {
                        anyhow::anyhow!("No open pull request to update")
                    })?;
                anyhow::ensure!(
                    pull.proposal.id == id && pull.head() == head,
                    "The reviewed pull request changed. Refresh before updating."
                );
                return self
                    .push_update(run, pull, pending, Some(&revision))
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("No new commits to push"));
            }
            (Publication::Pushing(job), Publish::Reconcile(id))
                if id == job.proposal.id =>
            {
                let (slot, target) =
                    self.source_for(run, &job.proposal.repo).await?;
                let vcs = self.repository(&slot).await?;
                return self
                    .push_submission(
                        by,
                        &claim,
                        job.clone(),
                        &target,
                        vcs.as_ref(),
                    )
                    .await;
            }
            (Publication::Opening(job), Publish::Reconcile(id))
                if id == job.proposal.id =>
            {
                let (_, target) =
                    self.source_for(run, &job.proposal.repo).await?;
                return self
                    .open_submission(by, &claim, job.clone(), &target, true)
                    .await;
            }
            (Publication::Local(local), Publish::Bookmark(id))
                if local.id == id =>
            {
                let slot = self.checkout_for(run).await?;
                anyhow::ensure!(
                    slot.source.forge().is_none(),
                    "The checkout is no longer local"
                );
                let vcs = self.repository(&slot).await?;
                vcs.record_bookmark(run, &local.revision).await?;
                return self
                    .report(run, Publication::Bookmarked(local.clone()))
                    .await;
            }
            (Publication::Prepared(plan), Publish::Open(edits))
                if edits.id == plan.id =>
            {
                (plan, edits)
            }
            _ => anyhow::bail!("The reviewed draft is no longer current."),
        };
        let (slot, source) = self.source_for(run, &plan.repo).await?;
        by.check(self, &source)?;
        let vcs = self.repository(&slot).await?;
        anyhow::ensure!(
            !vcs.has_local_edits(run).await?,
            "{run} has uncommitted local edits"
        );
        let (base, replayed) = replay(vcs.as_ref(), &source, run).await?;
        anyhow::ensure!(
            replayed.source.tip == plan.revision
                && plan.base == base
                && replayed.onto == plan.onto,
            "The change or base changed since review. Prepare the pull request again."
        );
        let proposal = Proposal {
            title: edits.title,
            body: edits.body,
            draft: edits.draft,
            keep_pushing: edits.keep_pushing,
            ..plan.clone()
        };
        let target =
            signed_target(vcs.as_ref(), &proposal, replayed, None).await?;
        let job = Submission {
            target,
            proposal,
            reviewers: edits.reviewers,
        };
        by.check(self, &source)?;
        self.report(run, Publication::Pushing(job.clone())).await?;
        self.push_submission(by, &claim, job, &source, vcs.as_ref())
            .await
    }

    async fn push_submission(
        &self,
        by: Publisher<'_>,
        claim: &Claim,
        job: Submission,
        source: &CloneTarget,
        vcs: &dyn Repository,
    ) -> anyhow::Result<ChangeReview> {
        let run = &claim.run;
        by.submission(self, source, &job)?;
        self.deliver(by, vcs, source, job.target.push.clone())
            .await?;
        self.checkpoint(run, Publication::Opening(job.clone()))
            .await?;
        self.open_submission(by, claim, job, source, false).await
    }

    async fn open_submission(
        &self,
        by: Publisher<'_>,
        claim: &Claim,
        job: Submission,
        source: &CloneTarget,
        recover: bool,
    ) -> anyhow::Result<ChangeReview> {
        let run = &claim.run;
        by.submission(self, source, &job)?;
        let forge = &source.forge;
        let request = job.request();
        let existing = if recover {
            forge.find_pull(&request).await?
        } else {
            None
        };
        let tracked = if let Some(opened) = existing {
            let status = forge
                .pull_status(&request.repo, opened.number.get(), None)
                .await?;
            anyhow::ensure!(
                status.head_sha == request.expected_head,
                "Branch moved after the push. Review the pull request before continuing."
            );
            let mut tracked = job.opened(opened);
            tracked.observe(status);
            tracked
        } else {
            by.check(self, source)?;
            let opened = forge.open_pull(request).await?;
            job.opened(opened)
        };
        if tracked.state() == PullState::Merged {
            return self.finish_review(claim, tracked, source).await;
        }
        self.report(run, Publication::Tracked(tracked)).await
    }

    async fn prepare_update(
        &self,
        run: &RunId,
        vcs: &dyn Repository,
        source: &CloneTarget,
        pull: &Tracked,
    ) -> anyhow::Result<Option<Published>> {
        let replayed = match vcs.replay_run(run, Some(pull.after())).await {
            Err(error) if error.is::<MissingReplayBase>() => {
                source.fetch(vcs).await?;
                vcs.replay_run(run, Some(pull.after())).await?
            }
            result => result?,
        };
        let Some(replayed) = replayed else {
            return Ok(None);
        };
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
        let Some((pull, pending)) = state
            .as_deref()
            .and_then(Publication::update_target)
            .filter(|(pull, _)| pull.proposal.keep_pushing)
        else {
            return Ok(false);
        };
        Ok(self.push_update(run, pull, pending, None).await?.is_some())
    }

    /// The caller holds the shipping lock. A manual update also holds the
    /// session claim and must match the exact revision the person reviewed.
    async fn push_update(
        &self,
        run: &RunId,
        pull: &Tracked,
        pending: Option<&Published>,
        reviewed: Option<&str>,
    ) -> anyhow::Result<Option<ChangeReview>> {
        let (slot, source) = self.source_for(run, &pull.proposal.repo).await?;
        let vcs = self.repository(&slot).await?;
        if let Some(revision) = reviewed {
            anyhow::ensure!(
                !revision.is_empty()
                    && revision != pull.published.source.tip
                    && vcs.run_head(run).await?.as_deref() == Some(revision)
                    && !vcs.has_local_edits(run).await?,
                "The local change differs from the reviewed revision."
            );
            let status = source.status(pull).await?;
            anyhow::ensure!(
                matches!(status.state, PullState::Open | PullState::Draft)
                    && status.head_sha == pull.head(),
                "The pull request changed. Refresh before updating."
            );
        }
        // A retry uses the checkpointed object. Only a fresh review of a
        // different revision can supersede it on the same remote head.
        let pending = pending.filter(|next| {
            reviewed.is_none_or(|revision| revision == next.source.tip)
        });
        let mut pull = pull.clone();
        let target = if let Some(target) = pending {
            target.clone()
        } else {
            match self.prepare_update(run, vcs.as_ref(), &source, &pull).await {
                Ok(None) => {
                    if pull.push_error.take().is_some() {
                        self.report(run, Publication::Tracked(pull)).await?;
                    }
                    return Ok(None);
                }
                Ok(Some(target)) => {
                    anyhow::ensure!(
                        reviewed.is_none_or(
                            |revision| revision == target.source.tip
                        ),
                        "The local revision changed during replay."
                    );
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
                    self.report(run, Publication::Tracked(pull)).await?;
                    return Err(error);
                }
            }
        };
        let push = target.push.clone();
        if let Err(error) = self
            .deliver(Publisher::Person, vcs.as_ref(), &source, push)
            .await
        {
            pull.push_error = Some(format!("{error:#}"));
            self.report(
                run,
                Publication::Updating {
                    previous: pull,
                    next: target,
                },
            )
            .await?;
            return Err(error);
        }
        pull.advance(target);
        let view = self.report(run, Publication::Tracked(pull)).await?;
        self.run_table().entry(run).pr_watch_wake.notify_one();
        Ok(Some(view))
    }

    pub async fn refresh_review(
        &self,
        run: &RunId,
    ) -> anyhow::Result<Option<ChangeReview>> {
        let Some(snapshot) = self.publication(run) else {
            return Ok(None);
        };
        let Some(pull) = snapshot.tracked() else {
            return Ok(None);
        };
        let (_, source) = self.source_for(run, &pull.proposal.repo).await?;
        let observed = source.status(pull).await;
        let lock = self.shipping_lock(run);
        let _guard = lock.lock().await;
        let current = self.publication(run);
        if !current
            .as_ref()
            .is_some_and(|state| Arc::ptr_eq(state, &snapshot))
        {
            return Ok(current.map(|state| state.view()));
        }
        let status = observed?;
        let mut pull = pull.clone();
        let pending = if let Publication::Updating { next, .. } =
            snapshot.as_ref()
        {
            if status.head_sha == next.push.commit {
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
        // A replacement head can be merged by someone else while our
        // guarded merge fails. Keep the local change available for follow-up.
        let confirmed = pull.head() == pull.published.push.commit
            || matches!(
                snapshot.as_ref(),
                Publication::Merging(job) if job.head() == pull.head()
            );
        if pull.state() == PullState::Merged && confirmed {
            let Some(claim) = self.try_claim(run) else {
                return Ok(Some(snapshot.view()));
            };
            return self.finish_review(&claim, pull, &source).await.map(Some);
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
            return Ok(Some(view));
        }
        self.report(run, state).await.map(Some)
    }

    pub async fn merge_pull_request(
        &self,
        run: &RunId,
        target: &MergeTarget,
        method: MergeMethod,
    ) -> anyhow::Result<ChangeReview> {
        self.merge_for(run, target, method, Publisher::Person).await
    }

    pub(super) async fn merge_for(
        &self,
        run: &RunId,
        target: &MergeTarget,
        method: MergeMethod,
        by: Publisher<'_>,
    ) -> anyhow::Result<ChangeReview> {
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
            &pull.target() == target,
            "The reviewed pull request or head changed. Refresh before merging."
        );
        anyhow::ensure!(
            pull.state() == PullState::Open,
            "The pull request is closed or still a draft"
        );
        let (slot, source) = self.source_for(run, &pull.proposal.repo).await?;
        by.check(self, &source)?;
        let vcs = self.repository(&slot).await?;
        anyhow::ensure!(
            published_all(vcs.as_ref(), run, pull).await?,
            "Push the local changes before merging {run}"
        );
        let expected = match by {
            Publisher::Person => None,
            Publisher::Inbox(_) => Some(heiko_ui_plugin::forge::ExpectedPull {
                base: &pull.proposal.base,
                branch: &pull.proposal.branch,
                sha: &pull.published.push.commit,
            }),
        };
        let checked_status = async || -> anyhow::Result<PullStatus> {
            let status = source
                .forge
                .pull_status(source.remote.as_str(), pull.number(), expected)
                .await?;
            anyhow::ensure!(
                status.head_sha == target.head,
                "The review head changed. Refresh before merging."
            );
            Ok(status)
        };
        let status = checked_status().await?;
        let mut pull = pull.clone();
        if status.state == PullState::Merged {
            pull.observe(status);
            return self.finish_review(&claim, pull, &source).await;
        }
        let approved = matches!(by, Publisher::Person)
            || (status.review
                == heiko_ui_plugin::forge::ReviewDecision::Approved
                && status.head_sha == pull.published.push.commit);
        pull.observe(status);
        let ready = Publication::Tracked(pull.clone());
        if !approved || !ready.view().pull().is_some_and(|p| p.ready_to_merge())
        {
            self.report(run, ready).await?;
            anyhow::bail!("Pull request is not ready to merge");
        }
        by.check(self, &source)?;
        self.checkpoint(run, Publication::Merging(pull.clone()))
            .await?;
        by.check(self, &source)?;
        let reply = source
            .forge
            .merge_pull(
                pull.proposal.repo.as_str(),
                pull.number(),
                pull.head(),
                method,
            )
            .await;
        // A lost response can have succeeded. The intent stays durable if
        // the confirming read fails as well.
        let status = checked_status().await?;
        pull.observe(status);
        if pull.state() != PullState::Merged {
            self.report(run, Publication::Tracked(pull)).await?;
            reply?;
            anyhow::bail!(
                "The forge has not confirmed the merge. Refresh before retrying."
            );
        }
        self.finish_review(&claim, pull, &source).await
    }

    async fn finish_review(
        &self,
        claim: &Claim,
        pull: Tracked,
        source: &CloneTarget,
    ) -> anyhow::Result<ChangeReview> {
        let run = &claim.run;
        let slot = self.checkout_for(run).await?;
        let vcs = self.repository(&slot).await?;
        let complete = published_all(vcs.as_ref(), run, &pull).await?;
        let state = if complete {
            Publication::Merged(pull)
        } else {
            Publication::Tracked(pull)
        };
        let view = self.report(run, state).await?;
        // The remote result and any unpushed files survive a fetch outage.
        if let Err(error) = source.fetch(vcs.as_ref()).await {
            eprintln!(
                "Could not refresh {} after merging: {error:#}",
                slot.name
            );
        }
        Ok(view)
    }
}

pub(super) fn ensure_pr_watcher(host: &Arc<Host>, run: RunId) {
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
        watch_checks(watch_host, run, wake).await;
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
        let delay = match host.refresh_review(&run).await {
            Ok(Some(ChangeReview::Pull(pull))) => {
                consecutive_errors = 0;
                let checks_running = match pull.state {
                    PrState::Merged | PrState::FollowUp => return,
                    PrState::Open {
                        checks: Checks::Running,
                        ..
                    } => true,
                    _ => false,
                };
                if checks_running {
                    host.pr_poll_fast
                } else {
                    host.pr_poll_idle
                }
            }
            Ok(_) => return,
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

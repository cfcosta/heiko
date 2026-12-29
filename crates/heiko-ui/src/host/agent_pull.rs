//! Authority for a single Inbox request on a change it started. A
//! checkout, an arbitrary run id or an issue number alone is insufficient.

use heiko_ui_plugin::{
    agents::{
        github::{Pull, PullAction},
        work::{RepositoryGrantId, RepositoryPermission},
    },
    forge::RepositoryName,
};
use serde_json::{Value, json};

use super::*;
use crate::pull_request::{ChangeReview, PrState, Publish};

/// Retain the actual grant identities across waits for a lock, a fetch,
/// signing, or a status check. A revoke and regrant is a new decision.
pub(super) struct Permit<'a> {
    caller: &'a conversations::PullCaller,
    checkout: RepoId,
    local: RepositoryGrantId,
    remote: RepositoryName,
    permission: RepositoryPermission,
    grant: RepositoryGrantId,
}

#[derive(Clone, Copy)]
pub(super) enum Publisher<'a> {
    Person,
    Inbox(&'a Permit<'a>),
}

impl Publisher<'_> {
    pub(super) fn submission(
        self,
        host: &Host,
        source: &CloneTarget,
        job: &publication::Submission,
    ) -> anyhow::Result<()> {
        if matches!(self, Self::Inbox(_)) {
            anyhow::ensure!(
                !job.proposal.keep_pushing && job.reviewers.is_empty(),
                "Only the person can enable later pushes or request reviewers"
            );
        }
        self.check(host, source)
    }

    /// Called at the point where the remote side effect starts. A request
    /// already sent to the forge can still complete after revocation.
    pub(super) fn check(
        self,
        host: &Host,
        target: &CloneTarget,
    ) -> anyhow::Result<()> {
        if let Self::Inbox(access) = self {
            access.current(host)?;
            anyhow::ensure!(
                target.remote == access.remote
                    && target.forge.id().is_github()
                    && target.forge.permits_agent_requests(),
                "Use the built-in GitHub connection for this checkout"
            );
        }
        Ok(())
    }
}

impl Permit<'_> {
    fn current(&self, host: &Host) -> anyhow::Result<()> {
        let agent = self.caller.agent;
        host.identity(agent)?;
        let allowed = host
            .catalog_state()
            .list
            .manageable(&self.checkout)
            .is_some_and(|slot| {
                slot.checkout_grant(agent) == Some(self.local)
                    && slot.github_permission(agent, self.permission)
                        == Some((&self.remote, self.grant))
            });
        anyhow::ensure!(
            allowed && self.caller.waiting(host),
            "The Inbox or repository permissions changed"
        );
        Ok(())
    }
}

impl Host {
    pub(super) async fn agent_pull(
        self: &Arc<Self>,
        caller: &conversations::PullCaller,
        request: Pull,
    ) -> anyhow::Result<Value> {
        let agent = caller.agent;
        self.inbox_control(agent, &caller.inbox).await?;
        let Pull {
            issue,
            repo,
            action,
        } = request;
        let missing = || {
            anyhow::anyhow!(
                "Use the local issue for a change started from your Inbox"
            )
        };
        let launched = self
            .store
            .launched(issues::issue_request(agent, &issue))
            .await?
            .ok_or_else(missing)?;
        let record = HostRecord::for_run(&self.store, &launched).await?;
        let run = RunId(launched.id.into());
        anyhow::ensure!(
            record.origin.owner == agent.scope()
                && record.issue.as_ref() == Some(&issue),
            "This issue does not own that change"
        );
        let checkout = record.origin.checkout.ok_or_else(missing)?;
        let local = record.checkout_grant.ok_or_else(missing)?;
        let permission = match action {
            PullAction::Prepare {} | PullAction::Open { .. } => {
                RepositoryPermission::GithubPublish
            }
            PullAction::Merge { .. } => RepositoryPermission::GithubMerge,
        };
        let grant = self.catalog_state().list.manageable(&checkout)
            .filter(|slot| slot.checkout_grant(agent) == Some(local))
            .and_then(|slot| slot.github_permission(agent, permission))
            .filter(|(name, _)| *name == &repo)
            .map(|(_, id)| id)
            .ok_or_else(|| anyhow::anyhow!("Check this issue's repository and its pull request permissions in Agent settings"))?;
        let permit = Permit {
            caller,
            checkout,
            local,
            remote: repo,
            permission,
            grant,
        };
        // Transport errors can carry tokens, private paths or response bodies.
        // Only the typed result and deliberately public diagnostics cross
        // back into the model's context.
        permit.current(self)?;
        let result = self.pull_action(&run, &permit, action).await;
        permit.current(self)?;
        result.map_err(|_| anyhow::anyhow!(
            "Could not complete the pull request action. Check its current proposal, head, review and checks in Review."
        ))
    }

    async fn pull_action(
        self: &Arc<Self>,
        run: &RunId,
        permit: &Permit<'_>,
        action: PullAction,
    ) -> anyhow::Result<Value> {
        let by = Publisher::Inbox(permit);
        let repo = &permit.remote;
        let review = match action {
            PullAction::Prepare {} => {
                // An interrupted open must resume the exact saved submission.
                let review = match self.review(run) {
                    Some(review @ ChangeReview::Publishing(_)) => review,
                    _ => self.prepare_for(run, by).await?,
                };
                let plan = review
                    .proposal()
                    .ok_or_else(|| anyhow::anyhow!("No draft"))?;
                anyhow::ensure!(
                    &plan.repo == repo && !plan.keep_pushing,
                    "Wrong draft"
                );
                return Ok(json!({
                    "repo":repo, "proposal":plan.id, "title":plan.title,
                    "body":plan.body, "base":plan.base, "revision":plan.revision,
                }));
            }
            PullAction::Open { proposal } => {
                let current = self
                    .review(run)
                    .ok_or_else(|| anyhow::anyhow!("No proposal"))?;
                anyhow::ensure!(current.id() == proposal, "Proposal changed");
                match current.publish() {
                    Some(
                        request @ (Publish::Open(_) | Publish::Reconcile(_)),
                    ) => self.publish_for(run, request, by).await?,
                    // A lost tool response must not open another PR.
                    _ => current,
                }
            }
            PullAction::Merge { number, head_sha } => {
                let Some(ChangeReview::Pull(pull)) = self.review(run) else {
                    anyhow::bail!("No pull request")
                };
                anyhow::ensure!(
                    &pull.proposal.repo == repo
                        && pull.pull.number.get() == number.get()
                        && pull.head == head_sha.as_str()
                        && pull.pushed == pull.head,
                    "The remote head no longer matches the published change"
                );
                if matches!(pull.state, PrState::Merged) {
                    ChangeReview::Pull(pull)
                } else {
                    self.merge_for(
                        run,
                        &pull.target(),
                        heiko_ui_plugin::forge::MergeMethod::Squash,
                        by,
                    )
                    .await?
                }
            }
        };
        let ChangeReview::Pull(pull) = review else {
            anyhow::bail!("No pull request")
        };
        anyhow::ensure!(&pull.proposal.repo == repo, "Repository changed");
        if matches!(pull.state, PrState::Open { .. }) {
            pull_request::ensure_pr_watcher(self, run.clone());
        }
        let number = pull.pull.number.get();
        let state = match pull.state {
            PrState::Open { draft: true, .. } => "draft",
            PrState::Open { .. } => "open",
            PrState::Closed => "closed",
            PrState::Merged | PrState::FollowUp => "merged",
        };
        Ok(json!({
            "repo":repo, "number":number, "head_sha":pull.head, "state":state,
            "url":format!("https://github.com/{repo}/pull/{number}"),
        }))
    }
}

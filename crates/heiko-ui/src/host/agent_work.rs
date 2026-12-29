//! Resolve the caller from the running tool, the change from its launch
//! receipt, and the review subject from committed repository history.

use anyhow::{Context, Result, ensure};
use heiko_ui_plugin::agents::{
    AgentId,
    work::{
        Assignment,
        Candidate,
        Decide,
        Decision,
        Eligibility,
        Operation,
        Progress,
        Report,
        RepositoryGrantId,
        Review,
        ReviewId,
        Snapshot,
        Subject,
        Submission,
    },
};
use serde_json::{Value, json};

use super::{conversations::ToolCaller, *};

pub(super) struct Change {
    pub(super) run: RunId,
    pub(super) checkout: RepoId,
    pub(super) grant: RepositoryGrantId,
}

enum Supervision {
    Inspect,
    Decide {
        receipt: ReviewId,
        decision: Decision,
    },
}

/// The host holds the run and issue until the operation completes. A
/// manual follow-up competes for the same run and supersedes old reviews.
struct CurrentCandidate {
    _claim: Claim,
    _issue: issues::OpeningIssue,
    repo: Arc<dyn Repository>,
    subject: Subject,
}

impl CurrentCandidate {
    async fn diff(&self) -> Result<Value> {
        let files = self
            .repo
            .diff(&self.subject.base, &self.subject.head)
            .await?;
        ensure!(!files.is_empty(), "This candidate contains no file changes");
        Ok(json!(files))
    }
}

impl Change {
    fn current(&self, host: &Host, caller: &ToolCaller) -> Result<()> {
        host.identity(caller.agent)?;
        let current = host
            .catalog_state()
            .list
            .manageable(&self.checkout)
            .and_then(|repo| repo.checkout_grant(caller.agent));
        ensure!(
            caller.waiting(host) && current == Some(self.grant),
            "The issuing turn or its original checkout grant has ended"
        );
        Ok(())
    }

    async fn repository(&self, host: &Host) -> Result<Arc<dyn Repository>> {
        let listed = host.checkout_by_id(&self.checkout)?;
        host.repository(&listed).await
    }

    async fn subject(&self, repo: &dyn Repository) -> Result<Subject> {
        ensure!(
            !repo.has_local_edits(&self.run).await?,
            "Commit all local edits before submitting the change"
        );
        repo.review_range(&self.run)
            .await?
            .context("There is no committed change to review")
    }

    async fn claim_candidate(
        &self,
        host: &Host,
        agent: AgentId,
        assignment: &Assignment,
        review: &Review,
    ) -> Result<CurrentCandidate> {
        let claim = host.claim_open(&self.run).await?;
        let repo = self.repository(host).await?;
        let subject = self.subject(repo.as_ref()).await?;
        ensure!(
            subject == review.candidate.subject,
            "The committed change has moved since submission"
        );
        let issue = host
            .open_issue(agent.scope(), assignment.checkout.issue.clone())
            .await?;
        ensure!(
            issue.snapshot.brief == assignment.brief,
            "The brief changed after delegation"
        );
        ensure!(
            matches!(&issue.snapshot.eligibility, Eligibility::Assigned { run } if run == &self.run),
            "This change must be the only active assignment on an unblocked issue"
        );
        Ok(CurrentCandidate {
            _claim: claim,
            _issue: issue,
            repo,
            subject,
        })
    }
}

impl Host {
    /// Same ownership proof for review and publication. Identifying a
    /// repository alone must never grant access to another run's diff.
    pub(super) async fn delegated_change(
        &self,
        agent: AgentId,
        issue: &IssueId,
    ) -> Result<Change> {
        const MISSING: &str =
            "Use the local issue for a change started from your Inbox";
        let row = self
            .store
            .launched(issues::issue_request(agent, issue))
            .await?
            .context(MISSING)?;
        let (checkout, grant) = row
            .origin
            .as_ref()
            .and_then(|origin| origin.delegated_checkout(agent, issue))
            .context(MISSING)?;
        Ok(Change {
            run: RunId(row.id.into()),
            checkout: checkout.clone(),
            grant,
        })
    }

    pub(super) async fn agent_work(
        self: &Arc<Self>,
        caller: &ToolCaller,
        operation: Operation,
    ) -> Result<Value> {
        ensure!(caller.waiting(self), "The issuing turn has ended");
        match operation {
            Operation::Pull(pull) => self.agent_pull(caller, pull).await,
            Operation::Report(report) => {
                self.report_change(caller, report).await
            }
            Operation::Inspect(issue) => {
                self.supervise_change(caller, issue, Supervision::Inspect)
                    .await
            }
            Operation::Decide(Decide {
                issue,
                receipt,
                decision,
            }) => {
                self.supervise_change(
                    caller,
                    issue,
                    Supervision::Decide { receipt, decision },
                )
                .await
            }
        }
    }

    async fn report_change(
        &self,
        caller: &ToolCaller,
        report: Report,
    ) -> Result<Value> {
        let record = HostRecord::load(&self.store, &caller.run.0).await?;
        let assignment = record
            .origin
            .delegation()
            .context("Only an assigned worker can report")?;
        let work = self
            .delegated_change(caller.agent, &assignment.issue)
            .await?;
        ensure!(
            work.run == caller.run,
            "This worker no longer owns the assignment"
        );
        work.current(self, caller)?;
        let worker = self
            .agent_control()?
            .executor(caller.agent, work.run.clone())?;
        let submission = match report {
            Report::Blocked { reason } => Submission::Blocked { reason },
            Report::Candidate { summary, evidence } => {
                let repo = work.repository(self).await?;
                let subject = work.subject(repo.as_ref()).await?;
                Submission::Candidate(Candidate {
                    subject,
                    summary,
                    evidence,
                })
            }
        };
        work.current(self, caller)?;
        worker.submit(submission).await?;
        Ok(json!({"status":"submitted"}))
    }

    async fn supervise_change(
        &self,
        caller: &ToolCaller,
        issue: IssueId,
        action: Supervision,
    ) -> Result<Value> {
        let agent = caller.agent;
        let control = self.inbox_control(agent, &caller.run).await?;
        let work = self.delegated_change(agent, &issue).await?;
        work.current(self, caller)?;
        let supervisor =
            control.supervisor(agent, work.run.clone(), caller.run.clone())?;
        let Snapshot {
            assignment,
            progress,
        } = supervisor.inspect().await?;
        ensure!(
            assignment.checkout.issue == issue
                && assignment.checkout.repository == work.checkout,
            "The checkout no longer matches this issue"
        );
        match action {
            Supervision::Inspect => {
                let mut view = json!({
                    "issue":issue, "run":work.run, "repository":work.checkout,
                    "brief":assignment.brief, "outcomes":assignment.brief.outcomes(),
                    "progress":progress,
                });
                if let Progress::Review(review) = &progress {
                    let current = work
                        .claim_candidate(self, agent, &assignment, review)
                        .await?;
                    view["diff"] = current.diff().await?;
                }
                work.current(self, caller)?;
                Ok(view)
            }
            Supervision::Decide { receipt, decision } => {
                let _current = match &progress {
                    Progress::Review(review) => Some(
                        work.claim_candidate(self, agent, &assignment, review)
                            .await?,
                    ),
                    // A retry after a lost answer has no new effect. The
                    // durable machine requires the exact original decision.
                    Progress::Decided { .. } => None,
                    _ => {
                        anyhow::bail!("There is no settled candidate to review")
                    }
                };
                work.current(self, caller)?;
                let result = match decision {
                    Decision::Accept { .. } => "accepted",
                    Decision::Reject { .. } => "rejected",
                };
                supervisor.decide(receipt, decision).await?;
                Ok(json!({"status":result}))
            }
        }
    }
}

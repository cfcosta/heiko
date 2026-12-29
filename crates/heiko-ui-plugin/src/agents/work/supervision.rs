//! A worker can submit observations. The requesting Inbox alone can
//! inspect an immutable candidate and decide what to tell the person.

use heiko_agent::tool::RunId;
use serde::{Deserialize, Serialize};

use super::{Brief, Checkout, CheckoutResult, IssueId, MessageText, RequestId};
use crate::registry::HostFuture;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assignment {
    pub checkout: Checkout,
    pub inbox: RunId,
    pub brief: Brief,
}

/// A worker supplies no revision, identity, result flag or review receipt.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Report {
    Candidate {
        summary: MessageText,
        evidence: Findings,
    },
    Blocked {
        reason: MessageText,
    },
}

/// One observation per outcome, in the order of the frozen brief.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Findings(
    #[serde(deserialize_with = "read_findings")] Vec<MessageText>,
);

fn read_findings<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Vec<MessageText>, D::Error> {
    let items = Vec::deserialize(d)?;
    if items.is_empty() {
        return Err(serde::de::Error::custom("Provide at least one finding"));
    }
    Ok(items)
}

impl Findings {
    pub fn covers(&self, brief: &Brief) -> bool {
        self.0.len() == brief.outcomes().len()
    }
}

pub use crate::vcs::ChangeRange as Subject;

/// Only a waiting tool on a live turn may ask the host for these effects.
pub enum Operation {
    Pull(crate::agents::github::Pull),
    Report(Report),
    Inspect(IssueId),
    Decide(Decide),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub subject: Subject,
    pub summary: MessageText,
    pub evidence: Findings,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Submission {
    Candidate(Candidate),
    Blocked { reason: MessageText },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ReviewId(pub RequestId);

/// A receipt belongs to one settled candidate, across restarts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    pub receipt: ReviewId,
    pub candidate: Candidate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Decision {
    Accept {
        findings: Findings,
        answer: MessageText,
    },
    Reject {
        reason: MessageText,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Decide {
    pub issue: IssueId,
    pub receipt: ReviewId,
    pub decision: Decision,
}

/// Observing a completed session never creates an acceptance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Progress {
    Running,
    Submitted,
    Attention {
        result: CheckoutResult,
        report: Option<Submission>,
    },
    Review(Review),
    Decided {
        review: Review,
        decision: Decision,
    },
    Superseded,
}

pub struct Snapshot {
    pub assignment: Assignment,
    pub progress: Progress,
}

/// Non-serializable capabilities bound by the host to the actual assignment.
pub trait Execute: Send + Sync {
    fn submit(&self, report: Submission) -> HostFuture<'_, anyhow::Result<()>>;
}

pub trait Supervise: Send + Sync {
    fn inspect(&self) -> HostFuture<'_, anyhow::Result<Snapshot>>;
    fn decide(
        &self,
        receipt: ReviewId,
        decision: Decision,
    ) -> HostFuture<'_, anyhow::Result<()>>;
}

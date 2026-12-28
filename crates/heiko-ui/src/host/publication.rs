//! Durable publication of one session's change. Only a completed bookmark
//! or a merged review with no remaining local work closes the session.

use heiko_ui_plugin::{
    forge::{OpenPull, Opened, PullState, PullStatus},
    points::IssuePr,
    vcs::{After, PreparedPush, PublishedStack},
};
use serde::{Deserialize, Serialize};

use crate::{
    pull_request::{
        ChangeReview,
        Checks,
        Local,
        MergeTarget,
        PrState,
        Proposal,
        PullRequest,
        Review,
    },
    view::Ending,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "phase",
    content = "data",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub(super) enum Publication {
    Local(Local),
    Bookmarked(Local),
    Prepared(Proposal),
    Pushing(Submission),
    Opening(Submission),
    Tracked(Tracked),
    Updating { previous: Tracked, next: Published },
    Merging(Tracked),
    Merged(Tracked),
}

/// The exact original stack and the object prepared for the remote.
/// The latter can differ from both the local tip and its replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Published {
    pub source: PublishedStack,
    pub push: PreparedPush,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Submission {
    pub proposal: Proposal,
    pub reviewers: Vec<String>,
    pub target: Published,
}

impl Submission {
    pub fn request(&self) -> OpenPull {
        let p = &self.proposal;
        OpenPull {
            repo: p.repo.to_string(),
            expected_head: self.target.push.commit.clone(),
            head: p.branch.clone(),
            base: p.base.clone(),
            title: p.title.clone(),
            body: p.body.clone(),
            draft: p.draft,
            reviewers: self.reviewers.clone(),
        }
    }

    pub fn opened(self, pull: Opened) -> Tracked {
        Tracked {
            status: Status::Waiting {
                draft: self.proposal.draft,
                requested: !self.reviewers.is_empty(),
                last_checks: None,
            },
            proposal: self.proposal,
            published: self.target,
            pull,
            push_error: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum Status {
    Waiting {
        draft: bool,
        requested: bool,
        last_checks: Option<String>,
    },
    Observed {
        reply: PullStatus,
        at: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Tracked {
    pub proposal: Proposal,
    pub published: Published,
    pub pull: Opened,
    status: Status,
    pub push_error: Option<String>,
}

impl Tracked {
    pub fn number(&self) -> u64 {
        self.pull.number.get()
    }

    pub fn observe(&mut self, reply: PullStatus) {
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        self.status = Status::Observed { reply, at };
    }

    pub fn state(&self) -> PullState {
        match &self.status {
            Status::Waiting { draft: true, .. } => PullState::Draft,
            Status::Waiting { .. } => PullState::Open,
            Status::Observed { reply, .. } => reply.state,
        }
    }

    pub fn live(&self) -> bool {
        matches!(self.state(), PullState::Open | PullState::Draft)
    }

    /// A reviewer's new commit is a replay base, never proof that we
    /// published a different local stack.
    pub fn head(&self) -> &str {
        match &self.status {
            Status::Waiting { .. } => &self.published.push.commit,
            Status::Observed { reply, .. } => &reply.head_sha,
        }
    }

    pub fn after(&self) -> After {
        After {
            head: self.head().to_owned(),
            published: self.published.source.clone(),
        }
    }

    fn checks_on(&self) -> Option<String> {
        match &self.status {
            Status::Waiting { last_checks, .. } => last_checks.clone(),
            Status::Observed { reply, .. } => Some(reply.head_sha.clone()),
        }
    }

    pub fn advance(&mut self, target: Published) {
        self.status = Status::Waiting {
            draft: self.state() == PullState::Draft,
            requested: false,
            last_checks: self.checks_on(),
        };
        self.published = target;
        self.push_error = None;
    }

    fn verdict(&self) -> (Checks, Review, bool) {
        match &self.status {
            Status::Waiting { requested, .. } => (
                Checks::Running,
                if *requested {
                    Review::Pending
                } else {
                    Review::None
                },
                false,
            ),
            Status::Observed { reply, .. } => {
                (reply.checks, reply.review, reply.mergeable == Some(true))
            }
        }
    }

    pub fn target(&self) -> MergeTarget {
        MergeTarget {
            id: self.proposal.id,
            number: self.pull.number,
            head: self.head().to_owned(),
        }
    }

    fn view(&self, complete: bool) -> PullRequest {
        let (checks, review, mergeable) = self.verdict();
        let state = match self.state() {
            PullState::Merged if complete => PrState::Merged,
            PullState::Merged => PrState::FollowUp,
            PullState::Closed => PrState::Closed,
            PullState::Open | PullState::Draft => PrState::Open {
                draft: self.state() == PullState::Draft,
                checks,
                review,
                mergeable,
                checks_on: self.checks_on(),
                push_error: self.push_error.clone(),
            },
        };
        PullRequest {
            proposal: self.proposal.clone(),
            pull: self.pull.clone(),
            state,
            revision: self.published.source.tip.clone(),
            pushed: self.published.push.commit.clone(),
            head: self.head().to_owned(),
        }
    }

    pub fn issue(&self) -> IssuePr {
        let state = match self.state() {
            PullState::Draft => "draft",
            PullState::Open => "open",
            PullState::Closed => "closed",
            PullState::Merged => "merged",
        };
        let (checks, review, _) = self.verdict();
        IssuePr {
            repo: self.proposal.repo.to_string(),
            number: self.number(),
            url: self.pull.url.clone(),
            state: state.to_owned(),
            checks: checks.as_issue_str().to_owned(),
            review: review.as_issue_str().to_owned(),
        }
    }
}

impl Publication {
    pub fn decode(id: &str, raw: &str) -> anyhow::Result<Self> {
        serde_json::from_str(raw).map_err(|error| {
            anyhow::anyhow!("invalid publication for {id}: {error}")
        })
    }

    pub fn ending(&self) -> Option<Ending> {
        match self {
            Self::Bookmarked(_) => Some(Ending::Bookmarked),
            Self::Merged(_) => Some(Ending::Merged),
            _ => None,
        }
    }

    pub fn tracked(&self) -> Option<&Tracked> {
        match self {
            Self::Tracked(pr)
            | Self::Updating { previous: pr, .. }
            | Self::Merging(pr) => Some(pr),
            _ => None,
        }
    }

    pub fn view(&self) -> ChangeReview {
        match self {
            Self::Local(local) => ChangeReview::Local(local.clone()),
            Self::Bookmarked(local) => ChangeReview::Bookmarked(local.clone()),
            Self::Prepared(p) => ChangeReview::Draft(p.clone()),
            Self::Pushing(job) | Self::Opening(job) => {
                ChangeReview::Publishing(job.proposal.clone())
            }
            Self::Tracked(p)
            | Self::Updating { previous: p, .. }
            | Self::Merging(p) => ChangeReview::Pull(p.view(false)),
            Self::Merged(p) => ChangeReview::Pull(p.view(true)),
        }
    }
}

pub(super) fn stored_ending(
    record: &heiko_store::RunRecord,
) -> anyhow::Result<Option<Ending>> {
    record
        .publication
        .as_deref()
        .map(|raw| Publication::decode(&record.id, raw))
        .transpose()
        .map(|p| p.and_then(|p| p.ending()))
}

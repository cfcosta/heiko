//! Durable publication of one session's change. Only a completed bookmark
//! or a merged review with no remaining local work closes the session.

use heiko_ui_plugin::{
    forge::{OpenPull, Opened, PullState, PullStatus, RepositoryName},
    points::IssuePr,
    vcs::{After, PreparedPush},
};
use serde::{Deserialize, Serialize};

use crate::{
    pull_request::{
        Checks,
        LocalBookmark,
        PrCommit,
        PrState,
        PullRequest,
        Review,
        Revisions,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Local {
    pub label: String,
    pub bookmark: String,
    pub revision: String,
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Proposal {
    pub label: String,
    pub repo: RepositoryName,
    pub branch: String,
    pub base: String,
    pub onto: String,
    pub revision: String,
    pub title: String,
    pub body: String,
    pub summary: String,
    pub tests: Option<String>,
    pub commits: Vec<PrCommit>,
    pub draft: bool,
    pub keep_pushing: bool,
}

/// The exact original stack and the object prepared for the remote.
/// The latter can differ from both the local tip and its replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Published {
    pub ancestors: Vec<String>,
    pub change: String,
    pub tip: String,
    pub sha: String,
}

impl Published {
    pub fn stack(&self) -> impl Iterator<Item = &String> {
        self.ancestors.iter().chain(std::iter::once(&self.tip))
    }

    pub fn push(
        &self,
        proposal: &Proposal,
        expected: Option<String>,
    ) -> PreparedPush {
        PreparedPush {
            branch: proposal.branch.clone(),
            expected,
            commit: self.sha.clone(),
        }
    }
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
            expected_head: self.target.sha.clone(),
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
            Status::Waiting { .. } => &self.published.sha,
            Status::Observed { reply, .. } => &reply.head_sha,
        }
    }

    pub fn after(&self) -> After {
        After {
            head: self.head().to_owned(),
            change_id: self.published.change.clone(),
            published_commits: self.published.stack().cloned().collect(),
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

    fn view(&self) -> PullRequest {
        let mut view = self.proposal.view();
        let (checks, review, mergeable) = self.verdict();
        let number = self.number();
        let url = self.pull.url.clone();
        view.revisions.revision = Some(self.published.tip.clone());
        view.revisions.pushed = Some(self.head().to_owned());
        view.revisions.checks_on = self.checks_on();
        view.push_error = self.push_error.clone();
        view.draft = self.state() == PullState::Draft;
        view.mergeable = mergeable;
        view.state = match self.state() {
            PullState::Merged => PrState::Merged { number, url },
            PullState::Closed => PrState::Closed { number, url },
            PullState::Open | PullState::Draft => PrState::Opened {
                number,
                url,
                checks,
                review,
                mergeable,
            },
        };
        view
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

impl Proposal {
    fn view(&self) -> PullRequest {
        PullRequest {
            repo: self.repo.to_string(),
            repo_name: self.label.clone(),
            head: self.branch.clone(),
            base: self.base.clone(),
            mergeable: true,
            title: self.title.clone(),
            body: self.body.clone(),
            summary: self.summary.clone(),
            tests: self.tests.clone(),
            commits: self.commits.clone(),
            draft: self.draft,
            keep_pushing: self.keep_pushing,
            state: PrState::Draft,
            revisions: Revisions {
                revision: Some(self.revision.clone()),
                tests_on: Some(self.revision.clone()),
                ..Revisions::default()
            },
            ..PullRequest::default()
        }
    }
}

impl Local {
    fn view(&self, recorded: bool) -> PullRequest {
        PullRequest {
            repo_name: self.label.clone(),
            head: self.bookmark.clone(),
            base: "local".into(),
            mergeable: true,
            title: self.title.clone(),
            body: self.body.clone(),
            summary: "Local bookmark".into(),
            state: if recorded {
                PrState::Merged {
                    number: 0,
                    url: String::new(),
                }
            } else {
                PrState::Draft
            },
            revisions: Revisions {
                revision: Some(self.revision.clone()),
                ..Revisions::default()
            },
            local_bookmarks: vec![LocalBookmark {
                repo: self.label.clone(),
                bookmark: self.bookmark.clone(),
                target: recorded.then(|| self.revision.clone()),
            }],
            ..PullRequest::default()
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
        matches!(self, Self::Merged(_) | Self::Bookmarked(_))
            .then_some(Ending::Merged { prs: 1 })
    }

    pub fn tracked(&self) -> Option<&Tracked> {
        match self {
            Self::Tracked(pr)
            | Self::Updating { previous: pr, .. }
            | Self::Merging(pr) => Some(pr),
            _ => None,
        }
    }

    pub fn draft(&self) -> Option<PullRequest> {
        match self {
            Self::Local(_)
            | Self::Prepared(_)
            | Self::Pushing(_)
            | Self::Opening(_) => Some(self.view()),
            _ => None,
        }
    }

    pub fn view(&self) -> PullRequest {
        match self {
            Self::Local(local) => local.view(false),
            Self::Bookmarked(local) => local.view(true),
            Self::Prepared(p) => p.view(),
            Self::Pushing(submission) | Self::Opening(submission) => {
                submission.proposal.view()
            }
            Self::Tracked(pr)
            | Self::Updating { previous: pr, .. }
            | Self::Merging(pr)
            | Self::Merged(pr) => pr.view(),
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

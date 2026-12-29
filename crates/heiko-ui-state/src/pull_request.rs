//! One change belongs to one session. Draft identity authorizes the
//! reviewed proposal. A merge also names the exact remote head.

use std::num::NonZeroU64;

pub use heiko_ui_plugin::{
    forge::{Checks, Opened, RepositoryName, ReviewDecision as Review},
    pr_draft::PrCommit,
};
use serde::{Deserialize, Serialize};

use crate::view::Ending;

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(transparent)]
#[cbor(transparent)]
pub struct DraftId(
    #[cbor(n(0), with = "heiko_crdt::canonical::cbor::uuid")] uuid::Uuid,
);

impl DraftId {
    pub fn fresh() -> Self {
        Self(uuid::Uuid::new_v4())
    }
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(deny_unknown_fields)]
pub struct Local {
    #[n(0)]
    pub id: DraftId,
    #[n(1)]
    pub label: String,
    #[n(2)]
    pub bookmark: String,
    #[n(3)]
    pub revision: String,
    #[n(4)]
    pub title: String,
    #[n(5)]
    pub body: String,
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    #[n(0)]
    pub id: DraftId,
    #[n(1)]
    pub label: String,
    #[n(2)]
    pub repo: RepositoryName,
    #[n(3)]
    pub branch: String,
    #[n(4)]
    pub base: String,
    #[n(5)]
    pub onto: String,
    #[n(6)]
    pub revision: String,
    #[n(7)]
    pub title: String,
    #[n(8)]
    pub body: String,
    #[n(9)]
    pub summary: String,
    #[n(10)]
    pub tests: Option<String>,
    #[n(11)]
    pub commits: Vec<PrCommit>,
    #[n(12)]
    pub draft: bool,
    #[n(13)]
    pub keep_pushing: bool,
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum ChangeReview {
    #[n(0)]
    Local(#[n(0)] Local),
    #[n(1)]
    Bookmarked(#[n(0)] Local),
    #[n(2)]
    Draft(#[n(0)] Proposal),
    /// A retry may reconcile this exact submission, never edit it.
    #[n(3)]
    Publishing(#[n(0)] Proposal),
    #[n(4)]
    Pull(#[n(0)] PullRequest),
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct PullRequest {
    #[n(0)]
    pub proposal: Proposal,
    #[n(1)]
    pub pull: Opened,
    /// The most recent local commit carried by this pull.
    #[n(2)]
    pub revision: String,
    /// The object we actually pushed, after replay and signing.
    #[n(3)]
    pub pushed: String,
    /// The branch can advance on the forge independently.
    #[n(4)]
    pub head: String,
    #[n(5)]
    pub state: PrState,
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum PrState {
    #[n(0)]
    Open {
        #[n(0)]
        draft: bool,
        #[n(1)]
        checks: Checks,
        #[n(2)]
        review: Review,
        #[n(3)]
        mergeable: bool,
        #[n(4)]
        checks_on: Option<String>,
        #[n(5)]
        push_error: Option<String>,
    },
    #[n(1)]
    Closed,
    #[n(2)]
    Merged,
    /// The forge merged a previous version while local work remained.
    #[n(3)]
    FollowUp,
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum Publish {
    #[n(0)]
    Bookmark(#[n(0)] DraftId),
    #[n(1)]
    Open(#[n(0)] Submission),
    #[n(2)]
    Reconcile(#[n(0)] DraftId),
    /// Add exactly the reviewed local changes to this remote head.
    #[n(3)]
    Update {
        #[n(0)]
        id: DraftId,
        #[n(1)]
        head: String,
        #[n(2)]
        revision: String,
    },
}

/// Only editable fields can come back from the client.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(deny_unknown_fields)]
pub struct Submission {
    #[n(0)]
    pub id: DraftId,
    #[n(1)]
    pub title: String,
    #[n(2)]
    pub body: String,
    #[n(3)]
    pub draft: bool,
    #[n(4)]
    pub keep_pushing: bool,
    #[n(5)]
    pub reviewers: Vec<String>,
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct MergeTarget {
    #[n(0)]
    pub id: DraftId,
    #[n(1)]
    pub number: NonZeroU64,
    #[n(2)]
    pub head: String,
}

impl ChangeReview {
    pub fn id(&self) -> DraftId {
        match self {
            Self::Local(local) | Self::Bookmarked(local) => local.id,
            Self::Draft(p) | Self::Publishing(p) => p.id,
            Self::Pull(p) => p.proposal.id,
        }
    }
    pub fn ending(&self) -> Option<Ending> {
        match self {
            Self::Bookmarked(_) => Some(Ending::Bookmarked),
            Self::Pull(p) if p.state == PrState::Merged => Some(Ending::Merged),
            _ => None,
        }
    }

    pub fn pull(&self) -> Option<&PullRequest> {
        match self {
            Self::Pull(p) => Some(p),
            _ => None,
        }
    }

    pub fn proposal(&self) -> Option<&Proposal> {
        match self {
            Self::Draft(p) | Self::Publishing(p) => Some(p),
            Self::Pull(p) => Some(&p.proposal),
            Self::Local(_) | Self::Bookmarked(_) => None,
        }
    }

    pub fn revision(&self) -> &str {
        match self {
            Self::Local(local) | Self::Bookmarked(local) => &local.revision,
            Self::Draft(p) | Self::Publishing(p) => &p.revision,
            Self::Pull(p) => &p.revision,
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Local(local) | Self::Bookmarked(local) => &local.label,
            Self::Draft(p) | Self::Publishing(p) => &p.label,
            Self::Pull(p) => &p.proposal.label,
        }
    }

    pub fn update(&self, revision: &str) -> Option<Publish> {
        let pull = self.pull()?;
        if !matches!(pull.state, PrState::Open { .. })
            || revision.is_empty()
            || revision == pull.revision
            || pull.head.is_empty()
        {
            return None;
        }
        Some(Publish::Update {
            id: pull.proposal.id,
            head: pull.head.clone(),
            revision: revision.to_owned(),
        })
    }

    pub fn publish(&self) -> Option<Publish> {
        match self {
            Self::Local(local) => Some(Publish::Bookmark(local.id)),
            Self::Draft(p) => Some(Publish::Open(Submission {
                id: p.id,
                title: p.title.clone(),
                body: p.body.clone(),
                draft: p.draft,
                keep_pushing: p.keep_pushing,
                reviewers: Vec::new(),
            })),
            Self::Publishing(p) => Some(Publish::Reconcile(p.id)),
            Self::Bookmarked(_) | Self::Pull(_) => None,
        }
    }
}

impl PullRequest {
    pub fn target(&self) -> MergeTarget {
        MergeTarget {
            id: self.proposal.id,
            number: self.pull.number,
            head: self.head.clone(),
        }
    }

    pub fn ready_to_merge(&self) -> bool {
        matches!(&self.state,PrState::Open{
            draft:false, checks:Checks::Passed|Checks::None, review:Review::Approved|Review::None|Review::Pending,mergeable:true,
            checks_on:Some(on),push_error:None,
        } if !on.is_empty() && on==&self.head)
    }

    pub fn needs_attention(&self) -> Option<String> {
        let PrState::Open {
            checks,
            review,
            mergeable,
            push_error,
            ..
        } = &self.state
        else {
            return None;
        };
        let at = format!("{}#{}", self.proposal.repo, self.pull.number);
        if let Some(err) = push_error {
            return Some(format!("{at}: push failed: {err}"));
        }
        if *checks == Checks::Failed {
            return Some(format!("{at}: checks failed"));
        }
        if *review == Review::ChangesRequested {
            return Some(format!("{at}: changes requested"));
        }
        if !mergeable && *checks != Checks::Running {
            return Some(format!("{at}: cannot merge yet"));
        }
        None
    }
}

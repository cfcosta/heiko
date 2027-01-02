//! The sender owns a request key. The recipient's tracker owns the receipt.

use std::collections::BTreeMap;

pub use heiko_identity::{Delegation, IssueId, RepositoryGrantId};
use serde::{Deserialize, Serialize};

use super::{AgentId, MessageText, NoticeId};
use crate::{RepoId, host::RequestId, registry::HostFuture};

mod supervision;
pub use supervision::*;

/// The only repository information an agent can request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Repository {
    pub id: RepoId,
    pub name: String,
    /// Distinguish same-named GitHub clones even with local access alone.
    /// Listing a name never grants a remote operation.
    #[serde(skip_serializing_if = "Option::is_none")]
    repo: Option<crate::forge::RepositoryName>,
    publish: bool,
    merge: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepositoryDecision {
    Allow,
    Decline,
}

/// A person's approval applies to exactly what they were shown. An
/// unlisted clone can only create a listing. An existing clone can only
/// receive a grant against its unchanged version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CheckoutListing {
    Unlisted,
    Registered { id: RepoId, version: RequestId },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepositoryRequest {
    pub repo: crate::forge::RepositoryName,
    pub listing: CheckoutListing,
    pub via: Option<super::Hop>,
}

/// Only the host can join a human decision to the original saved request.
pub struct RepositoryReview {
    pub agent: AgentId,
    pub notice: NoticeId,
    pub request: RepositoryRequest,
    pub decision: RepositoryDecision,
}

/// The answer sent to the requesting Inbox. A decline carries no checkout.
#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RepositoryAnswer {
    Declined {
        repo: crate::forge::RepositoryName,
    },
    Granted {
        repo: crate::forge::RepositoryName,
        repository: Repository,
    },
}

/// Work always starts from an issue on the caller's own tracker.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartChange {
    pub issue: IssueId,
    pub repository: RepoId,
}

/// A host-issued work session, watched until its first terminal outcome.
/// This record is private to the agent who requested the checkout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkout {
    /// Result delivery stays in the requesting turn's peer chain.
    pub via: Option<super::Hop>,
    pub run: heiko_agent::tool::RunId,
    pub issue: IssueId,
    pub repository: RepoId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckoutStatus {
    /// The first write is in flight or the checkout is still working.
    Running,
    /// The attempted start never committed, or the session was removed.
    Absent,
    Finished(CheckoutResult),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CheckoutResult {
    Completed { summary: String },
    Failed,
    Cancelled,
    Interrupted,
    Limit,
}

mod github_reads;
pub use github_reads::{
    GitHubCapability,
    GitHubReadChange,
    GitHubReads,
    GitHubRemoteGrants,
};

/// Only a person can change access. Read access names a remote and can
/// never implicitly authorize a local checkout or a write.
#[derive(
    Debug, Clone, PartialEq, Eq, Serialize, minicbor::Encode, minicbor::Decode,
)]
#[serde(tag = "scope", rename_all = "snake_case")]
pub enum RepositoryChange {
    #[n(0)]
    Registered(#[n(0)] RepositoryGrant),
    #[n(1)]
    Github(#[n(0)] GitHubReadChange),
}

impl RepositoryChange {
    pub fn agent(&self) -> AgentId {
        match self {
            Self::Registered(edit) => edit.agent,
            Self::Github(edit) => edit.agent,
        }
    }
}

impl From<RepositoryGrant> for RepositoryChange {
    fn from(value: RepositoryGrant) -> Self {
        Self::Registered(value)
    }
}

impl From<GitHubReadChange> for RepositoryChange {
    fn from(value: GitHubReadChange) -> Self {
        Self::Github(value)
    }
}

/// Each permission is granted independently for one agent and registration.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum RepositoryPermission {
    #[n(0)]
    Checkout,
    #[n(2)]
    GithubPublish,
    #[n(3)]
    GithubMerge,
}

/// A person's explicit choice. This command is absent from the model API.
#[derive(
    Debug, Clone, PartialEq, Eq, Serialize, minicbor::Encode, minicbor::Decode,
)]
pub struct RepositoryGrant {
    #[n(0)]
    pub agent: AgentId,
    #[n(1)]
    pub repo: RepoId,
    #[n(2)]
    pub version: RequestId,
    #[n(3)]
    pub permission: RepositoryPermission,
    #[n(4)]
    pub allow: bool,
}

/// Identifies one listing of a checkout. Grant edits leave it unchanged.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(transparent)]
#[cbor(transparent)]
pub struct RepositoryRegistration(#[n(0)] RequestId);

/// The registration owns local and publication grants. Hiding and re-adding a checkout
/// cannot restore permissions.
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
pub struct RepositoryAccess {
    #[n(0)]
    version: RequestId,
    #[n(1)]
    grants:
        BTreeMap<RepositoryPermission, BTreeMap<AgentId, RepositoryGrantId>>,
    #[n(2)]
    pub registration: RepositoryRegistration,
}

impl Default for RepositoryAccess {
    fn default() -> Self {
        Self {
            version: RequestId::fresh(),
            grants: BTreeMap::new(),
            registration: RepositoryRegistration(RequestId::fresh()),
        }
    }
}

impl RepositoryAccess {
    pub fn grant(
        &self,
        agent: AgentId,
        permission: RepositoryPermission,
    ) -> Option<RepositoryGrantId> {
        self.grants.get(&permission)?.get(&agent).copied()
    }

    pub fn checkout_grant(&self, agent: AgentId) -> Option<RepositoryGrantId> {
        self.grant(agent, RepositoryPermission::Checkout)
    }

    pub fn for_agent(
        &self,
        agent: AgentId,
        id: &RepoId,
        name: &str,
        origin: Option<&crate::forge::CloneSource>,
    ) -> Option<Repository> {
        self.checkout_grant(agent)?;
        let remote = origin.and_then(crate::forge::CloneSource::github);
        let allowed = |permission| {
            remote.is_some() && self.grant(agent, permission).is_some()
        };
        let publish = allowed(RepositoryPermission::GithubPublish);
        let merge = allowed(RepositoryPermission::GithubMerge);
        Some(Repository {
            id: id.clone(),
            name: name.to_owned(),
            repo: remote.cloned(),
            publish,
            merge,
        })
    }

    pub fn listing(&self, id: &RepoId) -> CheckoutListing {
        CheckoutListing::Registered {
            id: id.clone(),
            version: self.version,
        }
    }

    /// Capture the requested change against this exact listing.
    pub fn change(
        &self,
        repo: &RepoId,
        agent: AgentId,
        permission: RepositoryPermission,
        allow: bool,
    ) -> RepositoryGrant {
        RepositoryGrant {
            agent,
            repo: repo.clone(),
            version: self.version,
            permission,
            allow,
        }
    }

    /// The grant doubles as a durable receipt. If an interruption separates
    /// the catalog write from the Inbox write, that exact notice can finish
    /// without cloning or granting again. Revocation removes the receipt.
    pub fn approved(&self, agent: AgentId, notice: NoticeId) -> bool {
        self.checkout_grant(agent)
            == Some(RepositoryGrantId::from(notice.request_id()))
    }

    pub fn approve(
        &mut self,
        agent: AgentId,
        notice: NoticeId,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.checkout_grant(agent).is_none(),
            "Checkout already allowed"
        );
        self.set(
            agent,
            RepositoryPermission::Checkout,
            Some(RepositoryGrantId::from(notice.request_id())),
        );
        Ok(())
    }

    pub fn apply(&mut self, change: &RepositoryGrant) -> anyhow::Result<()> {
        if self.grant(change.agent, change.permission).is_some() == change.allow
        {
            return Ok(());
        }
        anyhow::ensure!(
            self.version == change.version,
            "Repository access changed. Choose again."
        );
        self.set(
            change.agent,
            change.permission,
            change
                .allow
                .then(|| RepositoryGrantId::from(RequestId::fresh())),
        );
        Ok(())
    }

    fn set(
        &mut self,
        agent: AgentId,
        permission: RepositoryPermission,
        grant: Option<RepositoryGrantId>,
    ) {
        let allowed = self.grants.entry(permission).or_default();
        if let Some(id) = grant {
            allowed.insert(agent, id);
        } else {
            allowed.remove(&agent);
            if allowed.is_empty() {
                self.grants.remove(&permission);
            }
        }
        self.version = RequestId::fresh();
    }
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(try_from = "String")]
pub struct RequestKey(String);

impl TryFrom<String> for RequestKey {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if (1..=96).contains(&value.len())
            && value.bytes().all(|c| {
                c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.')
            })
        {
            Ok(Self(value))
        } else {
            Err(
                "Use 1 to 96 letters, digits, dots, dashes or underscores for the request key",
            )
        }
    }
}

impl RequestKey {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Only explicitly shared text crosses into the other agent's tracker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "Input")]
pub struct Brief {
    title: String,
    description: String,
    criteria: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    criteria: Vec<String>,
}

impl TryFrom<Input> for Brief {
    type Error = &'static str;
    fn try_from(input: Input) -> Result<Self, Self::Error> {
        let Input {
            title,
            description,
            criteria,
        } = input;
        if title.trim().is_empty()
            || criteria.iter().any(|c| c.trim().is_empty())
        {
            return Err("A title and each acceptance criterion need text");
        }
        Ok(Self {
            title,
            description,
            criteria,
        })
    }
}

impl Brief {
    pub fn title(&self) -> &str {
        &self.title
    }

    /// An issue without an explicit checklist still has a deliverable.
    pub fn outcomes(&self) -> &[String] {
        if self.criteria.is_empty() {
            std::slice::from_ref(&self.title)
        } else {
            &self.criteria
        }
    }
}

/// Read together in one owner-local transaction. A ready issue cannot
/// carry an existing session or an outstanding dependency.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkIssue {
    pub id: IssueId,
    pub brief: Brief,
    pub eligibility: Eligibility,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum Eligibility {
    Ready,
    /// One unblocked change is still active on this issue.
    Assigned {
        run: heiko_agent::tool::RunId,
    },
    Unavailable {
        runs: Vec<heiko_agent::tool::RunId>,
        blockers: Vec<IssueId>,
    },
}

impl Eligibility {
    /// A launch receipt can be replayed even after the issue has closed.
    pub fn contains(&self, run: &heiko_agent::tool::RunId) -> bool {
        match self {
            Self::Ready => false,
            Self::Assigned { run: linked } => linked == run,
            Self::Unavailable { runs, .. } => runs.contains(run),
        }
    }
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub sender: Sender,
    pub key: RequestKey,
}

/// An agent, or an app that acts for itself. Both are written as their ID:
/// an agent's starts with a digit, which an app's never does.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(untagged)]
pub enum Sender {
    Agent(AgentId),
    App(super::apps::AppId),
}

impl Sender {
    pub fn agent(&self) -> Option<AgentId> {
        match self {
            Self::Agent(agent) => Some(*agent),
            Self::App(_) => None,
        }
    }
}

impl From<AgentId> for Sender {
    fn from(agent: AgentId) -> Self {
        Self::Agent(agent)
    }
}

impl std::fmt::Display for Sender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Agent(agent) => agent.fmt(f),
            Self::App(app) => app.fmt(f),
        }
    }
}

/// The host has already saved an assignment or a change of PR state.
/// These updates are delivered to the same tracker that owns the issue.
#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum Update {
    Assigned {
        run: heiko_agent::tool::RunId,
        issue: IssueId,
    },
    Published {
        run: heiko_agent::tool::RunId,
        change: PublishedChange,
    },
}

/// A publication names exactly one checkout or one remote pull.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PublishedChange {
    Bookmark { repo: String, bookmark: String },
    Pull { pr: crate::points::IssuePr },
}

/// The host resolves one authoritative local issue tracker.
pub trait Tracker: Send + Sync {
    /// A repeated publication reports false so it leaves cached boards intact.
    fn record<'a>(
        &'a self,
        owner: &'a crate::OwnerId,
        update: Update,
    ) -> HostFuture<'a, anyhow::Result<bool>>;

    /// Read a single brief, its direct blockers and linked sessions.
    fn work_issue<'a>(
        &'a self,
        owner: &'a crate::OwnerId,
        issue: &'a IssueId,
    ) -> HostFuture<'a, anyhow::Result<Option<WorkIssue>>>;

    /// Read the UI projection, including pull requests, for a client.
    fn lookup<'a>(
        &'a self,
        owner: &'a crate::OwnerId,
        issue: &'a IssueId,
    ) -> HostFuture<'a, anyhow::Result<Option<crate::points::IssueHead>>>;

    /// Repeating the same request and brief returns the same issue.
    fn file<'a>(
        &'a self,
        recipient: AgentId,
        request: &'a Request,
        brief: &'a Brief,
    ) -> HostFuture<'a, anyhow::Result<IssueId>>;

    /// List all issues in `owner`'s local tracker.
    fn list<'a>(
        &'a self,
        _owner: &'a crate::OwnerId,
    ) -> HostFuture<'a, anyhow::Result<Vec<crate::points::IssueHead>>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    /// Create a local issue in `owner`'s tracker.
    fn create_issue<'a>(
        &'a self,
        _owner: &'a crate::OwnerId,
        _title: &'a str,
        _description: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async {
            anyhow::bail!("Creating issues from apps is unavailable")
        })
    }

    /// Triage a local issue in `owner`'s tracker to `status`.
    fn triage_issue<'a>(
        &'a self,
        _owner: &'a crate::OwnerId,
        _issue: &'a IssueId,
        _status: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async {
            anyhow::bail!("Updating issues from apps is unavailable")
        })
    }

    /// Read a summary of `owner`'s memory store.
    fn memory_summary<'a>(
        &'a self,
        _owner: &'a crate::OwnerId,
    ) -> HostFuture<'a, anyhow::Result<serde_json::Value>> {
        Box::pin(async { Ok(serde_json::json!({"notes": 0})) })
    }

    /// Append a memory note to `owner`'s memory store.
    fn memory_note<'a>(
        &'a self,
        _owner: &'a crate::OwnerId,
        _text: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async {
            anyhow::bail!("Writing memory notes from apps is unavailable")
        })
    }
}

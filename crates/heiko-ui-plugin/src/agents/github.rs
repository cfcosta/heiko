//! A read can come from a program or an Inbox. Only the host can bind a
//! pull request action to an Inbox's own local issue and checkout.

use heiko_agent::tool::RunId;
use serde::{Deserialize, Serialize};

use super::{
    AgentId,
    work::{IssueId, Repository},
};
use crate::forge::RepositoryName;

/// Per-remote GitHub capability summary visible to an agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RepoAccess {
    pub repo: RepositoryName,
    pub read: bool,
    pub issues_write: bool,
    pub actions_write: bool,
}

/// What the person connected to work with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Connected {
    pub repositories: usize,
    /// The GitHub account, once signed in.
    pub github: Option<String>,
}

/// Checkout permission and GitHub remote permissions are independent.
#[derive(Debug, Default, Serialize)]
pub struct Access {
    pub repositories: Vec<Repository>,
    pub github: Vec<RepositoryName>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub github_grants: Vec<RepoAccess>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    Inbox { agent: AgentId, run: RunId },
    Program(AgentId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Issue,
    Pull,
    WorkflowRuns,
    Issues,
    Pulls,
    Releases,
}

impl Kind {
    pub fn is_single_item(self) -> bool {
        matches!(self, Self::Issue | Self::Pull)
    }
}

/// The same item number must reach the forge and round-trip through Luau.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u64")]
pub struct Number(u64);

impl Number {
    pub fn get(self) -> u64 {
        self.0
    }
}

impl TryFrom<u64> for Number {
    type Error = &'static str;
    fn try_from(value: u64) -> Result<Self, Self::Error> {
        match value {
            1..=9_007_199_254_740_991 => Ok(Self(value)),
            _ => Err(
                "Expected an exact positive GitHub issue or pull request number",
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "RawRead")]
pub struct Read {
    pub repo: RepositoryName,
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<Number>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRead {
    repo: RepositoryName,
    kind: Kind,
    #[serde(default)]
    number: Option<Number>,
    #[serde(default)]
    workflow: Option<String>,
    #[serde(default)]
    branch: Option<String>,
    #[serde(default)]
    event: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    labels: Option<Vec<String>>,
    #[serde(default)]
    assignee: Option<String>,
    #[serde(default)]
    base: Option<String>,
    #[serde(default)]
    limit: Option<u32>,
}

impl TryFrom<RawRead> for Read {
    type Error = &'static str;

    fn try_from(raw: RawRead) -> Result<Self, Self::Error> {
        if raw.kind.is_single_item() {
            if raw.number.is_none() {
                return Err(
                    "GitHub `issue` and `pull` reads require a positive `number`",
                );
            }
            if raw.workflow.is_some()
                || raw.branch.is_some()
                || raw.event.is_some()
                || raw.status.is_some()
                || raw.state.is_some()
                || raw.labels.is_some()
                || raw.assignee.is_some()
                || raw.base.is_some()
                || raw.limit.is_some()
            {
                return Err(
                    "Single-item GitHub reads do not take collection filters",
                );
            }
        } else if raw.number.is_some() {
            return Err("Collection GitHub polls do not take `number`");
        }
        Ok(Self {
            repo: raw.repo,
            kind: raw.kind,
            number: raw.number,
            workflow: raw.workflow,
            branch: raw.branch,
            event: raw.event,
            status: raw.status,
            state: raw.state,
            labels: raw.labels,
            assignee: raw.assignee,
            base: raw.base,
            limit: raw.limit,
        })
    }
}

impl Read {
    /// Human-readable label shown in **Triggers and timers**.
    pub fn describe(&self) -> String {
        match self.kind {
            Kind::Pull => format!(
                "GitHub PR {}#{}",
                self.repo,
                self.number.map_or(0, Number::get)
            ),
            Kind::Issue => format!(
                "GitHub issue {}#{}",
                self.repo,
                self.number.map_or(0, Number::get)
            ),
            Kind::WorkflowRuns => match self.workflow.as_deref() {
                Some(wf) => format!("GitHub workflows {} ({wf})", self.repo),
                None => format!("GitHub workflows {}", self.repo),
            },
            Kind::Issues => format!("GitHub issues {}", self.repo),
            Kind::Pulls => format!("GitHub PRs {}", self.repo),
            Kind::Releases => format!("GitHub releases {}", self.repo),
        }
    }
}

/// A proposal is bound to one prepared revision and base. The same id
/// identifies it for the desktop, a paired phone and a named agent.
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

/// A GitHub object name. Partial hashes and symbolic names never select
/// the head to merge.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct Head(String);

impl TryFrom<String> for Head {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if !matches!(value.len(), 40 | 64)
            || !value.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("Use the full head_sha returned for this pull request");
        }
        Ok(Self(value.to_ascii_lowercase()))
    }
}

impl Head {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// There is no generic Git write tool. The issue supplies the durable
/// checkout. The expected repository guards against a mistaken target.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pull {
    pub repo: RepositoryName,
    pub issue: IssueId,
    pub action: PullAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PullAction {
    Prepare {},
    Open { proposal: DraftId },
    Merge { number: Number, head_sha: Head },
}

/// Output of a scoped agent GitHub operation (`github.*` in codemode).
/// When an Actions job log exceeds the inline budget, `log_bytes` carries the
/// scrubbed full log so the tool wrapper can publish it as an artifact.
#[derive(Debug, Clone)]
pub struct OpOutput {
    pub value: serde_json::Value,
    pub log_bytes: Option<Vec<u8>>,
}

/// Typed domain operations exposed to agent codemode as `github.*` (ADR 0095).
/// No raw `rest` or `graphql` variant exists so per-repo capability checks
/// cannot be bypassed.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    IssuesList {
        repo: RepositoryName,
        #[serde(default)]
        state: Option<String>,
        #[serde(default)]
        labels: Option<Vec<String>>,
        #[serde(default)]
        assignee: Option<String>,
        #[serde(default)]
        since: Option<String>,
        #[serde(default)]
        limit: Option<u32>,
    },
    IssuesGet {
        repo: RepositoryName,
        number: Number,
    },
    IssuesComments {
        repo: RepositoryName,
        number: Number,
        #[serde(default)]
        since: Option<String>,
        #[serde(default)]
        limit: Option<u32>,
    },
    IssuesCreate {
        repo: RepositoryName,
        title: String,
        #[serde(default)]
        body: Option<String>,
        #[serde(default)]
        labels: Option<Vec<String>>,
        #[serde(default)]
        assignees: Option<Vec<String>>,
    },
    IssuesUpdate {
        repo: RepositoryName,
        number: Number,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        body: Option<String>,
        #[serde(default)]
        state: Option<String>,
        #[serde(default)]
        state_reason: Option<String>,
        #[serde(default)]
        labels: Option<Vec<String>>,
        #[serde(default)]
        assignees: Option<Vec<String>>,
    },
    IssuesComment {
        repo: RepositoryName,
        number: Number,
        body: String,
    },
    IssuesAddLabels {
        repo: RepositoryName,
        number: Number,
        labels: Vec<String>,
    },
    IssuesRemoveLabel {
        repo: RepositoryName,
        number: Number,
        label: String,
    },
    IssuesClose {
        repo: RepositoryName,
        number: Number,
        #[serde(default)]
        reason: Option<String>,
        #[serde(default)]
        comment: Option<String>,
    },
    PullsList {
        repo: RepositoryName,
        #[serde(default)]
        state: Option<String>,
        #[serde(default)]
        base: Option<String>,
        #[serde(default)]
        head: Option<String>,
        #[serde(default)]
        limit: Option<u32>,
    },
    PullsGet {
        repo: RepositoryName,
        number: Number,
    },
    PullsFiles {
        repo: RepositoryName,
        number: Number,
        #[serde(default)]
        limit: Option<u32>,
    },
    PullsReviews {
        repo: RepositoryName,
        number: Number,
        #[serde(default)]
        limit: Option<u32>,
    },
    PullsComments {
        repo: RepositoryName,
        number: Number,
        #[serde(default)]
        since: Option<String>,
        #[serde(default)]
        limit: Option<u32>,
    },
    PullsComment {
        repo: RepositoryName,
        number: Number,
        body: String,
    },
    ActionsWorkflows {
        repo: RepositoryName,
        #[serde(default)]
        limit: Option<u32>,
    },
    ActionsRuns {
        repo: RepositoryName,
        #[serde(default)]
        workflow: Option<String>,
        #[serde(default)]
        branch: Option<String>,
        #[serde(default)]
        event: Option<String>,
        #[serde(default)]
        status: Option<String>,
        #[serde(default)]
        actor: Option<String>,
        #[serde(default)]
        limit: Option<u32>,
    },
    ActionsRun {
        repo: RepositoryName,
        run_id: Number,
    },
    ActionsJobs {
        repo: RepositoryName,
        run_id: Number,
        #[serde(default)]
        filter: Option<String>,
        #[serde(default)]
        limit: Option<u32>,
    },
    ActionsJobLogs {
        repo: RepositoryName,
        job_id: Number,
        #[serde(default)]
        tail_lines: Option<u32>,
    },
    ActionsRunLogs {
        repo: RepositoryName,
        run_id: Number,
        #[serde(default)]
        failed_only: Option<bool>,
        #[serde(default)]
        max_jobs: Option<u32>,
        #[serde(default)]
        tail_lines: Option<u32>,
    },
    ActionsDispatch {
        repo: RepositoryName,
        workflow: String,
        #[serde(rename = "ref")]
        git_ref: String,
        #[serde(default)]
        inputs: Option<serde_json::Value>,
    },
    ActionsRerun {
        repo: RepositoryName,
        run_id: Number,
        #[serde(default)]
        failed_only: Option<bool>,
    },
    ActionsCancel {
        repo: RepositoryName,
        run_id: Number,
    },
    ReposGet {
        repo: RepositoryName,
    },
    ReposReleases {
        repo: RepositoryName,
        #[serde(default)]
        limit: Option<u32>,
    },
    ReposCommits {
        repo: RepositoryName,
        #[serde(default)]
        sha: Option<String>,
        #[serde(default)]
        path: Option<String>,
        #[serde(default)]
        author: Option<String>,
        #[serde(default)]
        since: Option<String>,
        #[serde(default)]
        until: Option<String>,
        #[serde(default)]
        limit: Option<u32>,
    },
    ReposCompare {
        repo: RepositoryName,
        base: String,
        head: String,
    },
    SearchIssues {
        query: String,
        #[serde(default)]
        sort: Option<String>,
        #[serde(default)]
        order: Option<String>,
        #[serde(default)]
        limit: Option<u32>,
    },
}

impl Operation {
    pub fn required_capability(&self) -> super::work::GitHubCapability {
        use super::work::GitHubCapability::*;
        match self {
            Self::IssuesCreate { .. }
            | Self::IssuesUpdate { .. }
            | Self::IssuesComment { .. }
            | Self::IssuesAddLabels { .. }
            | Self::IssuesRemoveLabel { .. }
            | Self::IssuesClose { .. }
            | Self::PullsComment { .. } => IssuesWrite,
            Self::ActionsDispatch { .. }
            | Self::ActionsRerun { .. }
            | Self::ActionsCancel { .. } => ActionsWrite,
            _ => Read,
        }
    }

    pub fn repo(&self) -> Option<&RepositoryName> {
        match self {
            Self::IssuesList { repo, .. }
            | Self::IssuesGet { repo, .. }
            | Self::IssuesComments { repo, .. }
            | Self::IssuesCreate { repo, .. }
            | Self::IssuesUpdate { repo, .. }
            | Self::IssuesComment { repo, .. }
            | Self::IssuesAddLabels { repo, .. }
            | Self::IssuesRemoveLabel { repo, .. }
            | Self::IssuesClose { repo, .. }
            | Self::PullsList { repo, .. }
            | Self::PullsGet { repo, .. }
            | Self::PullsFiles { repo, .. }
            | Self::PullsReviews { repo, .. }
            | Self::PullsComments { repo, .. }
            | Self::PullsComment { repo, .. }
            | Self::ActionsWorkflows { repo, .. }
            | Self::ActionsRuns { repo, .. }
            | Self::ActionsRun { repo, .. }
            | Self::ActionsJobs { repo, .. }
            | Self::ActionsJobLogs { repo, .. }
            | Self::ActionsRunLogs { repo, .. }
            | Self::ActionsDispatch { repo, .. }
            | Self::ActionsRerun { repo, .. }
            | Self::ActionsCancel { repo, .. }
            | Self::ReposGet { repo }
            | Self::ReposReleases { repo, .. }
            | Self::ReposCommits { repo, .. }
            | Self::ReposCompare { repo, .. } => Some(repo),
            Self::SearchIssues { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn read_validates_single_item_and_collection_feed_shapes() {
        let pr: Read = serde_json::from_value(json!({
            "repo": "acme/widgets",
            "kind": "pull",
            "number": 42,
        }))
        .unwrap();
        assert_eq!(pr.describe(), "GitHub PR acme/widgets#42");

        let wf: Read = serde_json::from_value(json!({
            "repo": "acme/widgets",
            "kind": "workflow_runs",
            "workflow": "ci.yml",
            "branch": "main",
            "status": "completed",
        }))
        .unwrap();
        assert_eq!(wf.describe(), "GitHub workflows acme/widgets (ci.yml)");
        assert!(wf.number.is_none());

        // Single-item read without number fails.
        assert!(
            serde_json::from_value::<Read>(json!({
                "repo": "acme/widgets",
                "kind": "issue",
            }))
            .is_err()
        );
        // Collection feed with number fails.
        assert!(
            serde_json::from_value::<Read>(json!({
                "repo": "acme/widgets",
                "kind": "releases",
                "number": 1,
            }))
            .is_err()
        );
    }
}

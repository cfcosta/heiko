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
#[serde(deny_unknown_fields)]
pub struct Read {
    pub repo: RepositoryName,
    pub kind: Kind,
    pub number: Number,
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

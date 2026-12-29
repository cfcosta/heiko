//! One named agent can read a granted GitHub issue or pull request.
//! Only the host can supply the caller. No tool arguments carry identity,
//! a remote URL, credentials or a write operation.

use heiko_agent::tool::RunId;
use serde::{Deserialize, Serialize};

use super::{AgentId, work::Repository};
use crate::forge::RepositoryName;

/// Checkout permission and GitHub read permission are independent.
#[derive(Debug, Default, Serialize)]
pub struct Access {
    pub repositories: Vec<Repository>,
    pub github: Vec<RepositoryName>,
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

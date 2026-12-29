//! The sender owns a request key. The recipient's tracker owns the receipt.

use serde::{Deserialize, Serialize};

use super::AgentId;
use crate::registry::HostFuture;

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
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub sender: AgentId,
    pub key: RequestKey,
}

/// A handoff can carry one result. Only the sender keeps the actual
/// proposal. The shared tracker and client receive its short summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "summary",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Answer<Code = super::apps::Label> {
    Reply(Report),
    Proposal(Code),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct Report(String);

impl TryFrom<String> for Report {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        let text = value.trim();
        if !(1..=super::MAX_TEXT).contains(&text.chars().count()) {
            return Err(
                "Send a nonempty handoff summary of at most 4000 characters",
            );
        }
        Ok(Self(text.to_owned()))
    }
}

/// The recipient must return a local id before the host can acknowledge work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct IssueId(String);

impl TryFrom<String> for IssueId {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.trim().is_empty() || value.trim() != value {
            return Err("Tracker did not return an issue id");
        }
        Ok(Self(value))
    }
}

impl IssueId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<IssueId> for String {
    fn from(value: IssueId) -> Self {
        value.0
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

    /// Read the authoritative local issue, independent of any checkout.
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
}

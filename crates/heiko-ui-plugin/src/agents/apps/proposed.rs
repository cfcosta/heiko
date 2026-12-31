//! A change to an app that a teammate proposed (ADR 0093). The person sees
//! it on a copy of the current records before it is live.

use serde::{Deserialize, Serialize};

use super::{Step, View};
use crate::{
    agents::{AgentId, MessageText, work::RequestKey},
    luau::TestResult,
};

/// A change nobody has decided on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposed {
    pub key: RequestKey,
    pub from: AgentId,
    pub summary: MessageText,
    /// The code. Publishing is bound to it.
    pub revision: String,
    /// The step that proposed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<Step>,
    /// Another program was installed since. The owner has to bring the
    /// change up to date.
    pub outdated: bool,
}

/// What the person decides about a change, or asks to see of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Review {
    Read,
    Publish { revision: String },
    Dismiss,
}

/// The change with a copy of the current records. It ran apart from the
/// app and changed nothing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preview {
    pub revision: String,
    pub drawn: Drawn,
    pub tests: Vec<TestResult>,
    pub files: Vec<ChangedFile>,
}

/// A program that passes its tests can still fail on the records of the
/// person.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Drawn {
    View(View),
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileChange {
    Added,
    Modified,
    Removed,
}

/// One file against the published one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangedFile {
    pub path: String,
    pub kind: FileChange,
    pub added: usize,
    pub removed: usize,
    pub diff: String,
}

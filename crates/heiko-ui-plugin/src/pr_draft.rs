//! The `heiko.pr-draft` slot (ADR 0070): composes a pull request draft's
//! branch name, title, body, summary, test line, and default flags from a
//! run's metadata and replayed commits.

use serde::{Deserialize, Serialize};

use crate::{registry::HostFuture, slots::Slot};

/// The slot.
pub const PR_DRAFT: Slot<dyn PrDraft> = Slot::new("heiko.pr-draft");

/// One commit included in the draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrDraftCommit {
    pub title: String,
    pub added: u32,
    pub removed: u32,
}

/// Inputs passed to the `heiko.pr-draft` slot when preparing a pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrDraftInput {
    pub repo: String,
    pub base: String,
    pub run_id: String,
    pub run_title: String,
    /// Unicode-safe default slug derived from the run's prompt.
    pub slug: String,
    pub prompt: String,
    pub answer: String,
    pub turns: u32,
    pub changed: usize,
    pub commits: Vec<PrDraftCommit>,
    /// Project issue id working on this run, when present (ADR 0077).
    #[serde(default)]
    pub issue_id: Option<String>,
    /// Project issue title, when titled (ADR 0077).
    #[serde(default)]
    pub issue_title: Option<String>,
    /// Linked external forge issues (`owner/repo#N`) to close in this PR.
    #[serde(default)]
    pub closes: Vec<String>,
    /// Other project repositories touched in the same multi-repo PR set.
    #[serde(default)]
    pub sibling_repos: Vec<String>,
}

/// Output returned by the `heiko.pr-draft` slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrDraftOutput {
    pub head: String,
    pub title: String,
    pub body: String,
    pub summary: String,
    #[serde(default)]
    pub tests: Option<String>,
    #[serde(default = "default_true")]
    pub draft: bool,
    #[serde(default = "default_true")]
    pub keep_pushing: bool,
}

fn default_true() -> bool {
    true
}

/// Composes pull request drafts.
pub trait PrDraft: Send + Sync {
    fn draft<'a>(
        &'a self,
        input: PrDraftInput,
    ) -> HostFuture<'a, anyhow::Result<PrDraftOutput>>;
}

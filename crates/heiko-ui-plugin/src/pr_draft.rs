//! The `heiko.pr-draft` slot (ADR 0070): composes a pull request draft's
//! branch name, title, body, summary, test line, and default flags from a
//! run's metadata and replayed commits.

use serde::{Deserialize, Serialize};

use crate::{registry::HostFuture, slots::Slot};

/// The slot.
pub const PR_DRAFT: Slot<dyn PrDraft> = Slot::new("heiko.pr-draft");

/// One commit included in the draft.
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
pub struct PrDraftCommit {
    #[n(0)]
    pub title: String,
    #[n(1)]
    pub added: u32,
    #[n(2)]
    pub removed: u32,
}

/// Inputs passed to the `heiko.pr-draft` slot when preparing a pull request.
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
pub struct PrDraftInput {
    #[n(0)]
    pub repo: String,
    #[n(1)]
    pub base: String,
    #[n(2)]
    pub run_id: String,
    #[n(3)]
    pub run_title: String,
    /// Unicode-safe default slug derived from the run's prompt.
    #[n(4)]
    pub slug: String,
    #[n(5)]
    pub prompt: String,
    #[n(6)]
    pub answer: String,
    #[n(7)]
    pub turns: u32,
    #[n(8)]
    pub changed: usize,
    #[n(9)]
    pub commits: Vec<PrDraftCommit>,
    /// Project issue id working on this run, when present (ADR 0077).
    #[n(10)]
    #[serde(default)]
    pub issue_id: Option<String>,
    /// Project issue title, when titled (ADR 0077).
    #[n(11)]
    #[serde(default)]
    pub issue_title: Option<String>,
    /// Linked external forge issues (`owner/repo#N`) to close in this PR.
    #[n(12)]
    #[serde(default)]
    pub closes: Vec<String>,
    /// Other project repositories touched in the same multi-repo PR set.
    #[n(13)]
    #[serde(default)]
    pub sibling_repos: Vec<String>,
}

/// Output returned by the `heiko.pr-draft` slot.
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
pub struct PrDraftOutput {
    #[n(0)]
    pub head: String,
    #[n(1)]
    pub title: String,
    #[n(2)]
    pub body: String,
    #[n(3)]
    pub summary: String,
    #[n(4)]
    #[serde(default)]
    pub tests: Option<String>,
    #[n(5)]
    #[serde(default = "default_true")]
    pub draft: bool,
    #[n(6)]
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

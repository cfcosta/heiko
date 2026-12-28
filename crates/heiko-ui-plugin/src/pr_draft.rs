//! The `heiko.pr-draft` slot (ADR 0070): composes a pull request draft's
//! title, body, summary, test line, and default flags from a
//! run's metadata and replayed commits.

use serde::{Deserialize, Serialize};

use crate::{registry::HostFuture, slots::Slot};

/// The slot.
pub const PR_DRAFT: Slot<dyn PrDraft> = Slot::new("heiko.pr-draft");

/// One commit included in the draft.
#[derive(
    Default,
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct PrCommit {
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
    #[n(4)]
    pub prompt: String,
    #[n(5)]
    pub answer: String,
    #[n(6)]
    pub turns: u32,
    #[n(7)]
    pub changed: usize,
    #[n(8)]
    pub commits: Vec<PrCommit>,
    /// Id of the local issue associated with this change.
    #[n(9)]
    pub issue_id: Option<String>,
    /// Title of the associated local issue.
    #[n(10)]
    pub issue_title: Option<String>,
    /// Linked external forge issues (`owner/repo#N`) to close in this PR.
    #[n(11)]
    pub closes: Vec<String>,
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
#[serde(deny_unknown_fields)]
pub struct PrDraftOutput {
    #[n(0)]
    pub title: String,
    #[n(1)]
    pub body: String,
    #[n(2)]
    pub summary: String,
    #[n(3)]
    pub tests: Option<String>,
    #[n(4)]
    pub draft: bool,
    #[n(5)]
    pub keep_pushing: bool,
}

/// Composes pull request drafts.
pub trait PrDraft: Send + Sync {
    fn draft<'a>(
        &'a self,
        input: PrDraftInput,
    ) -> HostFuture<'a, anyhow::Result<PrDraftOutput>>;
}

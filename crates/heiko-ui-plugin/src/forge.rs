//! Where repositories are hosted (ADR 0045): what the host clones from,
//! pushes to and opens pull requests on, through the [`FORGE`] slot's
//! plugin (heiko-github). A repository there is named by its full name,
//! such as `owner/name`.

use serde::{Deserialize, Serialize};

use crate::{registry::HostFuture, slots::Slot, vcs::Remote};

/// The slot the host reaches where repositories are hosted through.
pub const FORGE: Slot<dyn Forge> = Slot::new("heiko.forge");

/// A repository the signed-in account reaches.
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
pub struct ForgeRepo {
    /// Its full name, such as `owner/name`.
    #[n(0)]
    pub name: String,
    #[n(1)]
    pub description: String,
    /// Its default branch.
    #[n(2)]
    pub branch: String,
    /// When it was last pushed to, as the forge writes it; empty when
    /// it does not say.
    #[n(3)]
    pub pushed_at: String,
    /// The URL it clones from, when the forge says.
    #[n(4)]
    pub remote: Option<String>,
}

/// A pull request to open: its branch `head` onto `base` in `repo`, and
/// who to ask for reviews.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenPull {
    /// The repository's full name.
    pub repo: String,
    pub title: String,
    pub body: String,
    pub head: String,
    pub base: String,
    pub draft: bool,
    pub reviewers: Vec<String>,
}

/// A pull request the forge opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    pub number: u64,
    pub url: String,
}

/// How the checks on a commit stand.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[cbor(index_only)]
pub enum Checks {
    #[n(0)]
    Running,
    #[n(1)]
    Passed,
    #[n(2)]
    Failed,
    /// The repository runs no checks.
    #[n(3)]
    None,
}

/// Lifecycle state of a pull request on the forge (ADR 0077).
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[cbor(index_only)]
pub enum PullState {
    #[n(0)]
    Open,
    #[n(1)]
    Draft,
    #[n(2)]
    Merged,
    #[n(3)]
    Closed,
}

/// Aggregate review standing on an open pull request (ADR 0077).
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[cbor(index_only)]
pub enum ReviewDecision {
    #[n(0)]
    None,
    #[n(1)]
    Pending,
    #[n(2)]
    Approved,
    #[n(3)]
    ChangesRequested,
}

/// Strategy used when merging a pull request from heiko.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[cbor(index_only)]
pub enum MergeMethod {
    #[n(0)]
    Squash,
    #[n(1)]
    Merge,
    #[n(2)]
    Rebase,
}

impl MergeMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Squash => "squash",
            Self::Merge => "merge",
            Self::Rebase => "rebase",
        }
    }
}

/// Live status of a pull request on the forge (ADR 0077).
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
pub struct PullStatus {
    #[n(0)]
    pub state: PullState,
    #[n(1)]
    pub head_sha: String,
    #[n(2)]
    pub mergeable: Option<bool>,
    #[n(3)]
    pub review: ReviewDecision,
    #[n(4)]
    pub checks: Checks,
}

/// Metadata of an external issue on the forge (`owner/repo#number`).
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
pub struct ForgeIssue {
    #[n(0)]
    pub number: u64,
    #[n(1)]
    pub title: String,
    #[n(2)]
    pub body: String,
    #[n(3)]
    pub state: String,
    #[n(4)]
    pub url: String,
}

/// Where repositories are hosted: what fills [`FORGE`].
pub trait Forge: Send + Sync {
    /// Its name, for labels: `GitHub`.
    fn name(&self) -> &str;

    /// A name for its clones' directory under heiko's repositories, such
    /// as `github`.
    fn id(&self) -> &str;

    /// The URL `full_name` clones from.
    fn clone_url(&self, full_name: &str) -> String;

    /// The full name of the repository the Git URL `url` names, when it
    /// is one of the forge's, in any form Git takes (HTTPS, SSH, …).
    fn repository_of(&self, url: &str) -> Option<String>;

    /// The account signed in, if any.
    fn signed_in(&self) -> HostFuture<'_, Option<String>>;

    /// Where `full_name` fetches and pushes, with the sign-in's token;
    /// an error that says to sign in when no one is.
    fn remote<'a>(
        &'a self,
        full_name: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Remote>>;

    /// Why a push to `full_name` the forge refused (an HTTP 403) was
    /// refused, and what lets it through: what a person reads in place of
    /// Git's answer.
    fn push_refused<'a>(
        &'a self,
        full_name: &'a str,
    ) -> HostFuture<'a, String> {
        Box::pin(async move {
            format!(
                "{} refused the push to {full_name}: the sign-in may not write to it",
                self.name()
            )
        })
    }

    /// Whether the sign-in can push to `full_name`; false signed out.
    fn can_push<'a>(
        &'a self,
        full_name: &'a str,
    ) -> HostFuture<'a, anyhow::Result<bool>>;

    /// The repositories the sign-in reaches, the most recently pushed
    /// first.
    fn repos(&self) -> HostFuture<'_, anyhow::Result<Vec<ForgeRepo>>>;

    /// Opens `pull`, and asks its reviewers for reviews.
    fn open_pull(
        &self,
        pull: OpenPull,
    ) -> HostFuture<'_, anyhow::Result<Opened>>;

    /// How the checks on the commit `head` of `full_name` stand.
    fn checks<'a>(
        &'a self,
        full_name: &'a str,
        head: &'a str,
    ) -> HostFuture<'a, anyhow::Result<Checks>>;

    /// Reads the live state, head SHA, mergeability, review decision, and
    /// check standing of pull request `number` in `full_name` (ADR 0077).
    fn pull_status<'a>(
        &'a self,
        full_name: &'a str,
        number: u64,
    ) -> HostFuture<'a, anyhow::Result<PullStatus>> {
        let name = self.name().to_owned();
        let _ = (full_name, number);
        Box::pin(async move {
            anyhow::bail!("{name} does not implement `pull_status`")
        })
    }

    /// Merges pull request `number` in `full_name`, guarded by
    /// `expected_head_sha` so stale heads never merge (ADR 0077).
    fn merge_pull<'a>(
        &'a self,
        full_name: &'a str,
        number: u64,
        expected_head_sha: &'a str,
        method: MergeMethod,
    ) -> HostFuture<'a, anyhow::Result<String>> {
        let name = self.name().to_owned();
        let _ = (full_name, number, expected_head_sha, method);
        Box::pin(async move {
            anyhow::bail!("{name} does not implement `merge_pull`")
        })
    }

    /// Updates the Markdown description of pull request `number` in
    /// `full_name` (used to cross-link sibling PRs in a multi-repo batch).
    fn update_pull_body<'a>(
        &'a self,
        full_name: &'a str,
        number: u64,
        body: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        let name = self.name().to_owned();
        let _ = (full_name, number, body);
        Box::pin(async move {
            anyhow::bail!("{name} does not implement `update_pull`")
        })
    }

    /// Fetches issue `number` from `full_name` for optional GitHub Issue
    /// linking (ADR 0077).
    fn fetch_issue<'a>(
        &'a self,
        full_name: &'a str,
        number: u64,
    ) -> HostFuture<'a, anyhow::Result<ForgeIssue>> {
        let name = self.name().to_owned();
        let _ = (full_name, number);
        Box::pin(async move {
            anyhow::bail!("{name} does not implement `fetch_issue`")
        })
    }
}

//! Where repositories are hosted (ADR 0045): what the host clones from,
//! pushes to and opens pull requests on, through the [`FORGE`] slot's
//! plugin (heiko-github). A repository there is named by its full name,
//! such as `owner/name`.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{registry::HostFuture, slots::Slot, vcs::Remote};

/// Resolve the active forge once per operation. Its identity, URLs and
/// hooks must stay together even if plugin selection changes mid-request.
pub type ForgeSource = dyn Fn() -> Option<Arc<dyn Forge>> + Send + Sync;
pub const FORGE: Slot<ForgeSource> = Slot::new("heiko.forge");

/// Two portable path components. The same name is used in the forge API,
/// the credential lookup and the host's checkout path.
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(try_from = "String")]
pub struct RepositoryName(String);

impl RepositoryName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn component(part: &str) -> bool {
    (1..=255).contains(&part.len())
        && !matches!(part, "." | "..")
        && !part.eq_ignore_ascii_case(".git")
        && !part.eq_ignore_ascii_case(".jj")
        && part.bytes().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.')
        })
}

impl TryFrom<String> for RepositoryName {
    type Error = &'static str;

    fn try_from(full_name: String) -> Result<Self, Self::Error> {
        if full_name.split_once('/').is_some_and(|(owner, repo)| {
            component(owner) && !owner.starts_with('-') && component(repo)
        }) {
            Ok(Self(full_name))
        } else {
            Err("Expected a repository name of the form owner/name")
        }
    }
}

impl std::str::FromStr for RepositoryName {
    type Err = &'static str;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        name.to_owned().try_into()
    }
}

impl std::fmt::Display for RepositoryName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl<C> minicbor::Encode<C> for RepositoryName {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        _: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        e.str(self.as_str())?;
        Ok(())
    }
}

impl<'b, C> minicbor::Decode<'b, C> for RepositoryName {
    fn decode(
        d: &mut minicbor::Decoder<'b>,
        _: &mut C,
    ) -> Result<Self, minicbor::decode::Error> {
        d.str()?.parse().map_err(minicbor::decode::Error::message)
    }
}

/// A forge's namespace underneath the host's repository cache.
#[derive(
    Debug, Clone, PartialEq, Eq, Serialize, Deserialize, minicbor::Encode,
)]
#[serde(try_from = "String")]
#[cbor(transparent)]
pub struct ForgeId(#[n(0)] String);

impl<'b, C> minicbor::Decode<'b, C> for ForgeId {
    fn decode(
        d: &mut minicbor::Decoder<'b>,
        _: &mut C,
    ) -> Result<Self, minicbor::decode::Error> {
        Self::try_from(d.str()?.to_owned())
            .map_err(minicbor::decode::Error::message)
    }
}

impl TryFrom<String> for ForgeId {
    type Error = &'static str;

    fn try_from(id: String) -> Result<Self, Self::Error> {
        if component(&id) && !id.eq_ignore_ascii_case("local") {
            Ok(Self(id))
        } else {
            Err("Expected one directory name for the forge")
        }
    }
}

impl ForgeId {
    pub fn is_github(&self) -> bool {
        self.0 == "github"
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The forge and repository that supplied a registered clone.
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
pub struct CloneSource {
    #[n(0)]
    pub forge: ForgeId,
    #[n(1)]
    pub remote: RepositoryName,
}

impl CloneSource {
    pub fn github(&self) -> Option<&RepositoryName> {
        self.forge.is_github().then_some(&self.remote)
    }
}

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
    #[n(0)]
    pub name: RepositoryName,
    #[n(1)]
    #[serde(default)]
    pub description: String,
    #[n(2)]
    pub branch: String,
}

/// A pull request to open: its branch `head` onto `base` in `repo`, and
/// who to ask for reviews.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OpenPull {
    /// The repository's full name.
    pub repo: String,
    pub title: String,
    pub body: String,
    pub head: String,
    /// Commit already pushed to `head` and recorded before the HTTP request.
    pub expected_head: String,
    pub base: String,
    pub draft: bool,
    pub reviewers: Vec<String>,
}

/// A pull request the forge opened.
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
pub struct Opened {
    #[n(0)]
    pub number: std::num::NonZeroU64,
    #[serde(deserialize_with = "required_text")]
    #[n(1)]
    pub url: String,
}

/// How the checks on a commit stand.
#[derive(
    Default,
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
#[serde(rename_all = "snake_case")]
pub enum Checks {
    #[n(0)]
    Running,
    #[n(1)]
    Passed,
    #[n(2)]
    Failed,
    /// The repository runs no checks.
    #[n(3)]
    #[default]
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
#[serde(rename_all = "snake_case")]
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
    Default,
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
#[serde(rename_all = "snake_case")]
pub enum ReviewDecision {
    #[n(0)]
    #[default]
    None,
    #[n(1)]
    Pending,
    #[n(2)]
    Approved,
    #[n(3)]
    ChangesRequested,
}

impl Checks {
    pub fn label(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::None => "none",
        }
    }
}

/// A missing SHA cannot authorize a merge and a missing URL cannot name an opened PR.
fn required_text<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<String, D::Error> {
    let text = String::deserialize(de)?;
    if text.trim().is_empty() {
        return Err(serde::de::Error::custom("expected non-empty text"));
    }
    Ok(text)
}

#[derive(Deserialize)]
pub struct MergeReply {
    #[serde(deserialize_with = "required_text")]
    pub sha: String,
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
    #[serde(deserialize_with = "required_text")]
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

/// Extra facts a trusted forge must verify before reporting an approval
/// to an agent. A general status read supplies no such proof.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct ExpectedPull<'a> {
    pub base: &'a str,
    pub branch: &'a str,
    pub sha: &'a str,
}

/// One provider selected through [`FORGE`].
pub trait Forge: Send + Sync {
    /// Its name, for labels: `GitHub`.
    fn name(&self) -> &str;

    /// A name for its clones' directory under heiko's repositories, such
    /// as `github`.
    fn id(&self) -> &ForgeId;

    /// Only a trusted connection can act on behalf of an agent. Selecting a
    /// provider for personal use alone grants no access to agent requests.
    fn permits_agent_requests(&self) -> bool {
        false
    }

    /// The URL `full_name` clones from.
    fn clone_url(&self, full_name: &RepositoryName) -> String;

    /// The full name of the repository the Git URL `url` names, when it
    /// is one of the forge's, in any form Git takes (HTTPS, SSH, …).
    fn repository_of(&self, url: &str) -> Option<RepositoryName>;

    /// The account signed in, if any.
    fn signed_in(&self) -> HostFuture<'_, Option<String>>;

    /// Where `full_name` fetches and pushes, with the sign-in's token;
    /// an error that says to sign in when no one is.
    fn remote<'a>(
        &'a self,
        full_name: &'a RepositoryName,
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
        full_name: &'a RepositoryName,
    ) -> HostFuture<'a, anyhow::Result<bool>>;

    /// The repositories the sign-in reaches, the most recently pushed
    /// first.
    fn repos(&self) -> HostFuture<'_, anyhow::Result<Vec<ForgeRepo>>>;

    /// Reconcile an interrupted creation. Only a verified, unchanged branch
    /// with no matching PR permits a second creation attempt.
    fn find_pull<'a>(
        &'a self,
        pull: &'a OpenPull,
    ) -> HostFuture<'a, anyhow::Result<Option<Opened>>>;

    /// Opens `pull`, and asks its reviewers for reviews.
    fn open_pull(
        &self,
        pull: OpenPull,
    ) -> HostFuture<'_, anyhow::Result<Opened>>;

    /// Reads the live state, head SHA, mergeability, review decision, and
    /// check standing of pull request `number` in `full_name` (ADR 0077).
    fn pull_status<'a>(
        &'a self,
        full_name: &'a str,
        number: u64,
        expected: Option<ExpectedPull<'a>>,
    ) -> HostFuture<'a, anyhow::Result<PullStatus>>;

    /// Merges pull request `number` in `full_name`, guarded by
    /// `expected_head_sha` so stale heads never merge (ADR 0077).
    fn merge_pull<'a>(
        &'a self,
        full_name: &'a str,
        number: u64,
        expected_head_sha: &'a str,
        method: MergeMethod,
    ) -> HostFuture<'a, anyhow::Result<String>>;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forge_replies_require_a_real_pr_and_known_statuses() {
        use serde_json::{from_value, json};
        for value in [
            json!({"number":0,"url":"https://example.com/zero"}),
            json!({"number":1,"url":" "}),
            json!({"number":1}),
        ] {
            assert!(from_value::<super::Opened>(value).is_err());
        }
        let status = json!({"state":"open","head_sha":"abc","mergeable":null,"review":"changes_requested","checks":"running"});
        let parsed = from_value::<super::PullStatus>(status.clone()).unwrap();
        assert_eq!(parsed.review, super::ReviewDecision::ChangesRequested);
        assert_eq!(parsed.mergeable, None);
        for (field, bad) in [
            ("state", "accepted"),
            ("head_sha", ""),
            ("checks", "invalid"),
            ("review", "accepted"),
        ] {
            let mut malformed = status.clone();
            malformed[field] = json!(bad);
            assert!(
                from_value::<super::PullStatus>(malformed).is_err(),
                "{field}"
            );
        }
        assert!(from_value::<super::MergeReply>(json!({"sha":""})).is_err());
    }

    #[test]
    fn clone_source_checks_both_components_in_storage_and_on_the_wire() {
        for (forge, remote) in [("../cache", "org/repo"), ("github", "org/..")]
        {
            let record = serde_json::json!({"forge": forge, "remote": remote});
            assert!(serde_json::from_value::<CloneSource>(record).is_err());
            let wire = minicbor::to_vec((forge, remote)).unwrap();
            assert!(minicbor::decode::<CloneSource>(&wire).is_err());
        }
    }

    #[test]
    fn forge_names_have_the_same_grammar_at_every_boundary() {
        for invalid in [
            "../repo",
            "org/..",
            "org/.Git",
            ".jj/name",
            "org/./repo",
            "org/name/extra",
            "a/",
            "/repo",
            "org//repo",
            "me/dir\\file",
            "-org/name",
            "org/name?token=x",
            "org/%2e%2e",
            "org/é",
        ] {
            assert!(invalid.parse::<RepositoryName>().is_err(), "{invalid}");
            assert!(
                serde_json::from_value::<ForgeRepo>(
                    serde_json::json!({"name":invalid,"branch":"main"})
                )
                .is_err(),
                "{invalid}"
            );
            assert!(
                minicbor::decode::<RepositoryName>(
                    &minicbor::to_vec(invalid).unwrap()
                )
                .is_err(),
                "{invalid}"
            );
        }
        let expected = "org_v2/.github";
        let remote: RepositoryName = expected.parse().unwrap();
        assert_eq!(remote.as_str(), expected);
        assert_eq!(
            minicbor::decode::<RepositoryName>(
                &minicbor::to_vec(&remote).unwrap()
            )
            .unwrap(),
            remote
        );
        for id in [".", "..", "../cache", "foo/bar", "local", ".git", ".jj"] {
            assert!(ForgeId::try_from(id.to_owned()).is_err());
            assert!(
                minicbor::decode::<ForgeId>(&minicbor::to_vec(id).unwrap())
                    .is_err()
            );
        }
    }
}

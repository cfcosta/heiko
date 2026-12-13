//! Bounded read model and actions for the Review & ship screen.

use serde::{Deserialize, Serialize};

pub const MAX_REPOS: usize = 32;
pub const MAX_COMMITS: usize = 64;
pub const MAX_VALIDATIONS: usize = 64;
pub const MAX_BLOCKERS: usize = 32;

pub const LUAU_TYPES: &str = concat!(
    "export type ReviewStatusFreshness =\n",
    "    | { read kind: \"current\" }\n",
    "    | { read kind: \"stale\", read now_revision: string, read now_short: string }\n",
    "    | { read kind: \"unknown\" }\n",
    "export type ReviewStatusLink = {\n",
    "    read label: string,\n",
    "    read target: string,\n",
    "}\n",
    "export type ReviewStatusRepo = {\n",
    "    read repo: string,\n",
    "    read name: string,\n",
    "    read head_branch: string,\n",
    "    read base_branch: string,\n",
    "    read state_label: string,\n",
    "    read selected: boolean,\n",
    "    read revision: string?,\n",
    "    read pushed: string?,\n",
    "    read head_revision: string?,\n",
    "    read link: ReviewStatusLink?,\n",
    "}\n",
    "export type ReviewStatusValidation = {\n",
    "    read repo: string,\n",
    "    read kind: string,\n",
    "    read outcome: string,\n",
    "    read on_revision: string?,\n",
    "    read on_short: string,\n",
    "    read freshness: ReviewStatusFreshness,\n",
    "    read vouches: boolean,\n",
    "}\n",
    "export type ReviewStatusCommit = {\n",
    "    read title: string,\n",
    "    read added: number,\n",
    "    read removed: number,\n",
    "}\n",
    "export type ReviewStatus = {\n",
    "    read run: string,\n",
    "    read revision: string,\n",
    "    read title: string,\n",
    "    read summary: string?,\n",
    "    read stage: string,\n",
    "    read stage_key: string,\n",
    "    read step: number,\n",
    "    read steps: { read [number]: string },\n",
    "    read review_label: string?,\n",
    "    read error: string?,\n",
    "    read blockers: { read [number]: string },\n",
    "    read behind: { read [number]: string },\n",
    "    read selected_repo: string?,\n",
    "    read repos: { read [number]: ReviewStatusRepo },\n",
    "    read validations: { read [number]: ReviewStatusValidation },\n",
    "    read commits: { read [number]: ReviewStatusCommit },\n",
    "    read has_native_controls: boolean,\n",
    "    read diff_slot: string?,\n",
    "}\n",
    "export type ReviewStatusAction =\n",
    "    | { read kind: \"select_repo\", read repo: string, read revision: string? }\n",
    "    | { read kind: \"open_link\", read repo: string }\n",
    "    | { read kind: \"back_to_run\" }\n",
);

/// Returns true only for safe `http://` or `https://` external URLs with a
/// non-empty host and no whitespace or control characters.
pub fn is_safe_external_url(url: &str) -> bool {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    let Some(rest) = rest else {
        return false;
    };
    if rest.is_empty() || url.len() > 2048 {
        return false;
    }
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty() && !host.starts_with('.')
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Freshness {
    Current {},
    Stale {
        now_revision: String,
        now_short: String,
    },
    Unknown {},
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub label: String,
    pub target: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepoStatus {
    /// Full `owner/name` opaque repository identifier.
    pub repo: String,
    /// Display repository name.
    pub name: String,
    pub head_branch: String,
    pub base_branch: String,
    pub state_label: String,
    pub selected: bool,
    /// Full opaque commit revision carried by this pull request entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// Full opaque pushed branch revision on the forge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pushed: Option<String>,
    /// Full opaque run head revision for this repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<Link>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ValidationItem {
    pub repo: String,
    pub kind: String,
    pub outcome: String,
    /// Full opaque revision the validation ran on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_revision: Option<String>,
    pub on_short: String,
    pub freshness: Freshness,
    pub vouches: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommitItem {
    pub title: String,
    pub added: u32,
    pub removed: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub run: String,
    pub revision: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub stage: String,
    pub stage_key: String,
    pub step: usize,
    pub steps: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub blockers: Vec<String>,
    pub behind: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_repo: Option<String>,
    pub repos: Vec<RepoStatus>,
    pub validations: Vec<ValidationItem>,
    pub commits: Vec<CommitItem>,
    pub has_native_controls: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_slot: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    SelectRepo {
        repo: String,
        #[serde(default)]
        revision: Option<String>,
    },
    OpenLink {
        repo: String,
    },
    BackToRun {},
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub run: String,
    pub revision: String,
    pub action: Action,
}

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.run.is_empty() {
            return None;
        }
        let allowed = match &action {
            Action::SelectRepo { repo, revision } => self
                .repos
                .iter()
                .find(|entry| entry.repo == *repo)
                .is_some_and(|entry| {
                    entry.revision.as_deref() == revision.as_deref()
                }),
            Action::OpenLink { repo } => self
                .repos
                .iter()
                .find(|entry| entry.repo == *repo)
                .and_then(|entry| entry.link.as_ref())
                .is_some_and(|link| is_safe_external_url(&link.target)),
            Action::BackToRun {} => true,
        };
        allowed.then(|| Binding {
            run: self.run.clone(),
            revision: self.revision.clone(),
            action,
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL_REV_A: &str = "3f2a91c0aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const FULL_REV_B: &str = "3f2a91c0bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn sample_view() -> View {
        View {
            run: "retry-after".into(),
            revision: "rev-1".into(),
            title: "Honor retry-after".into(),
            summary: Some("3 files over 6 turns".into()),
            stage: "In review".into(),
            stage_key: "in_review".into(),
            step: 2,
            steps: vec![
                "Review".into(),
                "Open".into(),
                "Checks".into(),
                "Merge".into(),
            ],
            review_label: Some("Review: approved".into()),
            error: None,
            blockers: vec!["heiko-agent#142: checks ran on 3f2a91c0, the branch is at 3f2a91c0".into()],
            behind: Vec::new(),
            selected_repo: Some("cfcosta/heiko-agent".into()),
            repos: vec![
                RepoStatus {
                    repo: "cfcosta/heiko-agent".into(),
                    name: "heiko-agent".into(),
                    head_branch: "heiko/retry-after".into(),
                    base_branch: "main".into(),
                    state_label: "Open #142".into(),
                    selected: true,
                    revision: Some(FULL_REV_A.into()),
                    pushed: Some(FULL_REV_B.into()),
                    head_revision: Some(FULL_REV_A.into()),
                    link: Some(Link {
                        label: "Open on GitHub".into(),
                        target: "https://github.com/cfcosta/heiko-agent/pull/142"
                            .into(),
                    }),
                },
                RepoStatus {
                    repo: "cfcosta/heiko-plugins".into(),
                    name: "heiko-plugins".into(),
                    head_branch: "heiko/retry-after".into(),
                    base_branch: "main".into(),
                    state_label: "Draft".into(),
                    selected: false,
                    revision: Some(FULL_REV_B.into()),
                    pushed: None,
                    head_revision: Some(FULL_REV_B.into()),
                    link: None,
                },
            ],
            validations: vec![ValidationItem {
                repo: "heiko-agent".into(),
                kind: "Checks".into(),
                outcome: "passed".into(),
                on_revision: Some(FULL_REV_A.into()),
                on_short: "3f2a91c0".into(),
                freshness: Freshness::Stale {
                    now_revision: FULL_REV_B.into(),
                    now_short: "3f2a91c0".into(),
                },
                vouches: false,
            }],
            commits: vec![CommitItem {
                title: "feat: retry-after".into(),
                added: 42,
                removed: 8,
            }],
            has_native_controls: true,
            diff_slot: None,
        }
    }

    #[test]
    fn review_status_rejects_shortened_revision_prefix_and_unsafe_urls() {
        let view = sample_view();
        // Exact full opaque revision binds.
        let exact = view
            .bind(Action::SelectRepo {
                repo: "cfcosta/heiko-agent".into(),
                revision: Some(FULL_REV_A.into()),
            })
            .expect("full revision binds");
        assert!(view.admits(&exact));

        // Shortened 8-char prefix MUST NOT bind.
        assert!(
            view.bind(Action::SelectRepo {
                repo: "cfcosta/heiko-agent".into(),
                revision: Some("3f2a91c0".into()),
            })
            .is_none()
        );
        // Same 8-char prefix with different full SHA MUST NOT bind.
        assert!(
            view.bind(Action::SelectRepo {
                repo: "cfcosta/heiko-agent".into(),
                revision: Some(FULL_REV_B.into()),
            })
            .is_none()
        );
        // Missing revision when repo carries one MUST NOT bind.
        assert!(
            view.bind(Action::SelectRepo {
                repo: "cfcosta/heiko-agent".into(),
                revision: None,
            })
            .is_none()
        );

        // Safe link binds; repo without link does not.
        let link = view
            .bind(Action::OpenLink {
                repo: "cfcosta/heiko-agent".into(),
            })
            .expect("safe link binds");
        assert!(view.admits(&link));
        assert!(
            view.bind(Action::OpenLink {
                repo: "cfcosta/heiko-plugins".into(),
            })
            .is_none()
        );

        // Unsafe URLs are rejected even if somehow present in a View.
        let mut bad_url = view.clone();
        bad_url.repos[0].link = Some(Link {
            label: "Bad".into(),
            target: "javascript:alert(1)".into(),
        });
        assert!(
            bad_url
                .bind(Action::OpenLink {
                    repo: "cfcosta/heiko-agent".into(),
                })
                .is_none()
        );

        assert!(is_safe_external_url("https://github.com/org/repo/pull/1"));
        assert!(is_safe_external_url("http://localhost:8080/pr/1"));
        assert!(!is_safe_external_url("javascript:alert(1)"));
        assert!(!is_safe_external_url("file:///etc/passwd"));
        assert!(!is_safe_external_url("https://"));
        assert!(!is_safe_external_url("https://github.com/a b"));
        assert!(!is_safe_external_url("https://github.com/\nfoo"));

        // Stale view revision rejects prior binding.
        let mut stale = view;
        stale.revision = "rev-2".into();
        assert!(!stale.admits(&exact));
        assert!(!stale.admits(&link));
    }
}

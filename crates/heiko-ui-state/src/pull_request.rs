//! Pull requests and local bookmarks shipped from a run (ADR 0023, ADR
//! 0077): the multi-repository draft the host composes from the run's
//! commits across touched repositories, and live CI / review / merge
//! standing once opened on the forge.

use serde::{Deserialize, Serialize};

const fn default_true() -> bool {
    true
}

/// A commit a pull request carries, with its line counts.
#[derive(
    Debug,
    Clone,
    Default,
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

#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum Checks {
    #[n(0)]
    Running,
    #[n(1)]
    Passed,
    #[n(2)]
    Failed,
    /// The repository runs no checks.
    #[default]
    #[n(3)]
    None,
}

/// Aggregate code-review standing on an open pull request (ADR 0077).
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "snake_case")]
pub enum Review {
    #[default]
    #[n(0)]
    None,
    #[n(1)]
    Pending,
    #[n(2)]
    Approved,
    #[n(3)]
    ChangesRequested,
}

impl Review {
    pub fn as_issue_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::ChangesRequested => "changes_requested",
        }
    }
}

impl Checks {
    pub fn as_issue_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::None => "none",
        }
    }
}

#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum PrState {
    /// The user is still editing it.
    #[default]
    #[n(0)]
    Draft,
    #[n(1)]
    Creating,
    #[n(2)]
    Opened {
        #[n(0)]
        number: u64,
        #[n(1)]
        url: String,
        #[n(2)]
        checks: Checks,
        #[n(3)]
        #[serde(default)]
        review: Review,
        #[n(4)]
        #[serde(default = "default_true")]
        mergeable: bool,
    },
    #[n(3)]
    Merging {
        #[n(0)]
        number: u64,
        #[n(1)]
        url: String,
    },
    #[n(4)]
    Merged {
        #[n(0)]
        number: u64,
        #[n(1)]
        url: String,
    },
    #[n(5)]
    Closed {
        #[n(0)]
        number: u64,
        #[n(1)]
        url: String,
    },
    #[n(6)]
    Failed(#[n(0)] String),
}

impl PrState {
    pub fn is_open_or_done(&self) -> bool {
        matches!(
            self,
            Self::Opened { .. }
                | Self::Merging { .. }
                | Self::Merged { .. }
                | Self::Closed { .. }
        )
    }

    pub fn is_live(&self) -> bool {
        matches!(self, Self::Opened { .. } | Self::Merging { .. })
    }

    pub fn number_and_url(&self) -> Option<(u64, &str)> {
        match self {
            Self::Opened { number, url, .. }
            | Self::Merging { number, url }
            | Self::Merged { number, url }
            | Self::Closed { number, url } => Some((*number, url.as_str())),
            Self::Draft | Self::Creating | Self::Failed(_) => None,
        }
    }
}

/// The revisions one repository's entry in a pull request set is bound to
/// (ADR 0082): what it carries, where its branch is, and what its tests and
/// checks ran on. Validation reads as current only while the revision it
/// ran on is still the one it vouches for.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Revisions {
    /// The run's commit this entry carries, in hex: the run's head when the
    /// draft was written, then the last of the run's commits pushed.
    #[n(0)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// The branch's head on the forge, once pushed.
    #[n(1)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pushed: Option<String>,
    /// The run's commit the tests in the description passed on.
    #[n(2)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tests_on: Option<String>,
    /// The branch head the forge last reported checks for.
    #[n(3)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks_on: Option<String>,
}

/// An additional repository's pull request in a multi-repo run (ADR 0077).
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct RepoPullRequest {
    /// `owner/name`.
    #[n(0)]
    pub repo: String,
    /// Short repository name in the project (`heiko-plugins`).
    #[n(1)]
    #[serde(default)]
    pub repo_name: String,
    #[n(2)]
    pub head: String,
    #[n(3)]
    pub base: String,
    #[n(4)]
    pub mergeable: bool,
    #[n(5)]
    pub summary: String,
    #[n(6)]
    pub tests: Option<String>,
    #[n(7)]
    pub title: String,
    #[n(8)]
    pub body: String,
    #[n(9)]
    pub commits: Vec<PrCommit>,
    #[n(10)]
    #[serde(default)]
    pub draft: bool,
    #[n(11)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push_error: Option<String>,
    #[n(12)]
    pub state: PrState,
    #[n(13)]
    #[serde(default)]
    pub revisions: Revisions,
}

/// A local bookmark (`ship/<issue-or-slug>`) kept for a touched repository
/// that has no GitHub remote (ADR 0077).
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct LocalBookmark {
    #[n(0)]
    pub repo: String,
    #[n(1)]
    pub bookmark: String,
    /// Last commit SHA this run wrote to `bookmark`, used for CAS updates.
    #[n(2)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

/// Per-repository title/description overrides sent when shipping a
/// multi-repo pull request set.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct PrDraftEdit {
    #[n(0)]
    pub repo: String,
    #[n(1)]
    pub title: String,
    #[n(2)]
    pub body: String,
}

#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct PullRequest {
    /// `owner/name` (empty when shipping local-only bookmarks with 0 forge PRs).
    #[n(0)]
    pub repo: String,
    /// Short repository name in the project (`heiko-agent`).
    #[n(1)]
    #[serde(default)]
    pub repo_name: String,
    /// The branch heiko pushes.
    #[n(2)]
    pub head: String,
    #[n(3)]
    pub base: String,
    /// Whether the head merges into the base cleanly.
    #[n(4)]
    pub mergeable: bool,
    /// What the run it comes from did: `3 files over 6 turns`.
    #[n(5)]
    pub summary: String,
    /// The tests the run passed, in words: `14 tests passed, 4 new`.
    #[n(6)]
    pub tests: Option<String>,
    #[n(7)]
    pub title: String,
    /// The description, written from the run.
    #[n(8)]
    pub body: String,
    #[n(9)]
    pub commits: Vec<PrCommit>,
    #[n(10)]
    pub draft: bool,
    /// Push the run's later turns to the same branch.
    #[n(11)]
    pub keep_pushing: bool,
    /// Last follow-up push error on the primary repository, if any.
    #[n(12)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push_error: Option<String>,
    #[n(13)]
    pub state: PrState,
    /// What the primary repository's entry is bound to (ADR 0082).
    #[n(14)]
    #[serde(default)]
    pub revisions: Revisions,
    /// Additional GitHub repositories touched by this run (ADR 0077).
    #[n(15)]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub siblings: Vec<RepoPullRequest>,
    /// Local-only repositories touched by this run (`ship/<slug>`).
    #[n(16)]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub local_bookmarks: Vec<LocalBookmark>,
}

impl PullRequest {
    /// Whether the pull request set has been opened on the forge (or shipped).
    pub fn is_open(&self) -> bool {
        self.state.is_open_or_done()
            || self.siblings.iter().any(|s| s.state.is_open_or_done())
    }

    /// Whether at least one pull request in the set is currently open/merging.
    pub fn has_live_prs(&self) -> bool {
        (!self.repo.is_empty() && self.state.is_live())
            || self.siblings.iter().any(|s| s.state.is_live())
    }

    /// Total number of forge pull requests in this set.
    pub fn total_prs(&self) -> usize {
        usize::from(!self.repo.is_empty()) + self.siblings.len()
    }

    /// Iterates `(repo, repo_name, head, base, title, state)` across all
    /// forge pull requests in this set.
    pub fn all_states(
        &self,
    ) -> impl Iterator<Item = (&str, &str, &str, &str, &str, &PrState)> {
        let primary = (!self.repo.is_empty()).then_some((
            self.repo.as_str(),
            if self.repo_name.is_empty() {
                self.repo.as_str()
            } else {
                self.repo_name.as_str()
            },
            self.head.as_str(),
            self.base.as_str(),
            self.title.as_str(),
            &self.state,
        ));
        let rest = self.siblings.iter().map(|s| {
            (
                s.repo.as_str(),
                if s.repo_name.is_empty() {
                    s.repo.as_str()
                } else {
                    s.repo_name.as_str()
                },
                s.head.as_str(),
                s.base.as_str(),
                s.title.as_str(),
                &s.state,
            )
        });
        primary.into_iter().chain(rest)
    }

    /// Whether every pull request in the set has merged.
    pub fn all_merged(&self) -> bool {
        let mut count = 0;
        for (_, _, _, _, _, state) in self.all_states() {
            count += 1;
            if !matches!(state, PrState::Merged { .. }) {
                return false;
            }
        }
        count > 0
    }

    /// Iterates `(repo, draft, push_error, state)` across all forge pull
    /// requests in this set.
    fn all_repo_meta(
        &self,
    ) -> impl Iterator<Item = (&str, bool, Option<&str>, &PrState)> {
        let primary = (!self.repo.is_empty()).then_some((
            self.repo.as_str(),
            self.draft,
            self.push_error.as_deref(),
            &self.state,
        ));
        let rest = self.siblings.iter().map(|s| {
            (s.repo.as_str(), s.draft, s.push_error.as_deref(), &s.state)
        });
        primary.into_iter().chain(rest)
    }

    /// Whether any open pull request has failing CI, requested changes,
    /// merge conflicts, or an unresolved follow-up push error.
    pub fn needs_attention(&self) -> Option<String> {
        for (repo, _, push_error, state) in self.all_repo_meta() {
            if !matches!(state, PrState::Merged { .. })
                && let Some(err) = push_error
                && !err.is_empty()
            {
                if let Some((number, _)) = state.number_and_url() {
                    return Some(format!(
                        "{repo}#{number}: push failed: {err}"
                    ));
                }
                return Some(format!("{repo}: push failed: {err}"));
            }
            if let PrState::Opened {
                number,
                checks,
                review,
                mergeable,
                ..
            } = state
            {
                if *checks == Checks::Failed {
                    return Some(format!("{repo}#{number}: checks failed"));
                }
                if *review == Review::ChangesRequested {
                    return Some(format!("{repo}#{number}: changes requested"));
                }
                if !mergeable {
                    return Some(format!("{repo}#{number}: merge conflict"));
                }
            }
        }
        None
    }

    /// Whether all non-merged pull requests in the set are non-draft,
    /// conflict-free, have no unresolved push errors, and have passing (or
    /// no) checks with no requested changes or pending Running checks.
    pub fn ready_to_merge(&self) -> bool {
        if !self.has_live_prs() {
            return false;
        }
        if self.repo.is_empty() && self.draft {
            return false;
        }
        let mut any_open = false;
        for (_, draft, push_error, state) in self.all_repo_meta() {
            match state {
                PrState::Merged { .. } => {}
                PrState::Opened {
                    checks: Checks::Passed | Checks::None,
                    review: Review::Approved | Review::None | Review::Pending,
                    mergeable: true,
                    ..
                } => {
                    if draft || push_error.is_some_and(|err| !err.is_empty()) {
                        return false;
                    }
                    any_open = true;
                }
                _ => return false,
            }
        }
        any_open
    }

    /// The description's first paragraph, for the phone.
    pub fn short_body(&self) -> String {
        let first = self.body.split("\n\n").next().unwrap_or_default();
        first.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_body_is_the_first_paragraph_on_one_line() {
        let pr = PullRequest {
            repo: "a/b".into(),
            head: "heiko/x".into(),
            base: "main".into(),
            mergeable: true,
            title: "t".into(),
            body: "one\ntwo\n\nthree".into(),
            draft: true,
            keep_pushing: true,
            state: PrState::Draft,
            ..PullRequest::default()
        };
        assert_eq!(pr.short_body(), "one two");
        assert!(!pr.is_open());
    }

    #[test]
    fn multi_repo_attention_and_merge_readiness() {
        let mut pr = PullRequest {
            repo: "acme/api".into(),
            head: "heiko/is-1".into(),
            base: "main".into(),
            mergeable: true,
            title: "Ship auth".into(),
            state: PrState::Opened {
                number: 10,
                url: "https://github.com/acme/api/pull/10".into(),
                checks: Checks::Passed,
                review: Review::Approved,
                mergeable: true,
            },
            siblings: vec![RepoPullRequest {
                repo: "acme/web".into(),
                head: "heiko/is-1".into(),
                base: "main".into(),
                mergeable: true,
                title: "Ship auth UI".into(),
                state: PrState::Opened {
                    number: 20,
                    url: "https://github.com/acme/web/pull/20".into(),
                    checks: Checks::Failed,
                    review: Review::None,
                    mergeable: true,
                },
                ..RepoPullRequest::default()
            }],
            ..PullRequest::default()
        };
        assert_eq!(
            pr.needs_attention().as_deref(),
            Some("acme/web#20: checks failed")
        );
        assert!(!pr.ready_to_merge());

        pr.siblings[0].state = PrState::Opened {
            number: 20,
            url: "https://github.com/acme/web/pull/20".into(),
            checks: Checks::Passed,
            review: Review::Approved,
            mergeable: true,
        };
        assert_eq!(pr.needs_attention(), None);
        assert!(pr.ready_to_merge());
    }

    fn draw_checks(tc: &hegel::TestCase) -> Checks {
        use hegel::generators as gs;
        match tc.draw(gs::integers::<u8>().min_value(0).max_value(3)) {
            0 => Checks::Running,
            1 => Checks::Passed,
            2 => Checks::Failed,
            _ => Checks::None,
        }
    }

    fn draw_review(tc: &hegel::TestCase) -> Review {
        use hegel::generators as gs;
        match tc.draw(gs::integers::<u8>().min_value(0).max_value(3)) {
            0 => Review::None,
            1 => Review::Pending,
            2 => Review::Approved,
            _ => Review::ChangesRequested,
        }
    }

    fn draw_state(tc: &hegel::TestCase, number: u64) -> PrState {
        use hegel::generators as gs;
        let url = format!("https://github.com/acme/r/pull/{number}");
        match tc.draw(gs::integers::<u8>().min_value(0).max_value(6)) {
            0 => PrState::Draft,
            1 => PrState::Creating,
            2 => PrState::Opened {
                number,
                url,
                checks: draw_checks(tc),
                review: draw_review(tc),
                mergeable: tc.draw(gs::booleans()),
            },
            3 => PrState::Merging { number, url },
            4 => PrState::Merged { number, url },
            5 => PrState::Closed { number, url },
            _ => PrState::Failed("boom".into()),
        }
    }

    #[hegel::test(test_cases = 200)]
    fn pull_request_state_aggregation_laws(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let has_primary = tc.draw(gs::booleans());
        let draft = tc.draw(gs::booleans());
        let primary_push_err =
            tc.draw(gs::booleans()).then(|| "lease rejected".to_owned());
        let primary_state = draw_state(&tc, 10);
        let sibling_count =
            tc.draw(gs::integers::<usize>().min_value(0).max_value(4));
        let siblings: Vec<RepoPullRequest> = (0..sibling_count)
            .map(|i| RepoPullRequest {
                repo: format!("acme/sib-{i}"),
                repo_name: format!("sib-{i}"),
                head: "heiko/feat".into(),
                base: "main".into(),
                mergeable: true,
                title: format!("Sib {i}"),
                draft: tc.draw(gs::booleans()),
                push_error: tc
                    .draw(gs::booleans())
                    .then(|| format!("push failed on sib-{i}")),
                state: draw_state(&tc, 20 + i as u64),
                ..RepoPullRequest::default()
            })
            .collect();
        let local_count =
            tc.draw(gs::integers::<usize>().min_value(0).max_value(3));
        let local_bookmarks: Vec<LocalBookmark> = (0..local_count)
            .map(|i| LocalBookmark {
                repo: format!("local-{i}"),
                bookmark: "ship/feat".into(),
                target: None,
            })
            .collect();
        let pr = PullRequest {
            repo: if has_primary {
                "acme/primary".into()
            } else {
                String::new()
            },
            repo_name: if has_primary {
                "primary".into()
            } else {
                String::new()
            },
            head: "heiko/feat".into(),
            base: "main".into(),
            mergeable: true,
            title: "Primary".into(),
            draft,
            push_error: primary_push_err,
            state: primary_state,
            siblings,
            local_bookmarks,
            ..PullRequest::default()
        };

        let states: Vec<&PrState> =
            pr.all_states().map(|(_, _, _, _, _, s)| s).collect();
        assert_eq!(pr.total_prs(), states.len());

        // Mutual exclusion: needs_attention and ready_to_merge never coexist.
        let attention = pr.needs_attention();
        let ready = pr.ready_to_merge();
        assert!(
            !(attention.is_some() && ready),
            "needs_attention ({attention:?}) and ready_to_merge cannot both hold"
        );

        let any_unmerged_draft = pr
            .all_repo_meta()
            .any(|(_, d, _, s)| d && !matches!(s, PrState::Merged { .. }));
        if any_unmerged_draft || (!has_primary && draft) {
            assert!(!ready, "draft PR sets are never ready_to_merge");
        }

        if pr.all_merged() {
            assert!(pr.total_prs() > 0);
            assert!(!pr.has_live_prs());
            assert!(!ready);
            assert_eq!(attention, None);
        }

        // Single-bad-PR dominance oracle (includes per-repo push errors).
        let any_bad = pr.all_repo_meta().any(|(_, _, push_err, s)| {
            let has_push_err = !matches!(s, PrState::Merged { .. })
                && push_err.is_some_and(|e| !e.is_empty());
            has_push_err
                || matches!(
                    s,
                    PrState::Opened {
                        checks: Checks::Failed,
                        ..
                    } | PrState::Opened {
                        review: Review::ChangesRequested,
                        ..
                    } | PrState::Opened {
                        mergeable: false,
                        ..
                    }
                )
        });
        assert_eq!(attention.is_some(), any_bad);
        if any_bad {
            assert!(!ready);
        }

        // Exact ready_to_merge oracle.
        let any_opened =
            states.iter().any(|s| matches!(s, PrState::Opened { .. }));
        let all_clear = pr.all_repo_meta().all(|(_, d, push_err, s)| match s {
            PrState::Merged { .. } => true,
            PrState::Opened {
                checks: Checks::Passed | Checks::None,
                review: Review::Approved | Review::None | Review::Pending,
                mergeable: true,
                ..
            } => !d && push_err.is_none_or(str::is_empty),
            _ => false,
        });
        assert_eq!(ready, !(draft && !has_primary) && any_opened && all_clear);

        // Local-only sets with zero forge PRs never report forge states.
        if !has_primary && pr.siblings.is_empty() {
            assert!(!pr.has_live_prs());
            assert!(!pr.all_merged());
            assert!(!ready);
            assert_eq!(attention, None);
        }
    }

    #[test]
    fn draft_sibling_blocks_ready_to_merge_even_when_primary_is_ready() {
        let mut pr = PullRequest {
            repo: "acme/api".into(),
            head: "heiko/feat".into(),
            base: "main".into(),
            mergeable: true,
            draft: false,
            state: PrState::Opened {
                number: 1,
                url: "https://github.com/acme/api/pull/1".into(),
                checks: Checks::Passed,
                review: Review::Approved,
                mergeable: true,
            },
            siblings: vec![RepoPullRequest {
                repo: "acme/web".into(),
                head: "heiko/feat".into(),
                base: "main".into(),
                mergeable: true,
                draft: true,
                state: PrState::Opened {
                    number: 2,
                    url: "https://github.com/acme/web/pull/2".into(),
                    checks: Checks::Passed,
                    review: Review::Approved,
                    mergeable: true,
                },
                ..RepoPullRequest::default()
            }],
            ..PullRequest::default()
        };
        assert!(!pr.ready_to_merge());
        pr.siblings[0].draft = false;
        assert!(pr.ready_to_merge());
        pr.draft = true;
        assert!(!pr.ready_to_merge());
    }

    #[test]
    fn per_repo_push_error_surfaces_attention_and_blocks_merge() {
        let mut pr = PullRequest {
            repo: "acme/api".into(),
            head: "heiko/feat".into(),
            base: "main".into(),
            mergeable: true,
            state: PrState::Opened {
                number: 1,
                url: "https://github.com/acme/api/pull/1".into(),
                checks: Checks::Passed,
                review: Review::Approved,
                mergeable: true,
            },
            siblings: vec![RepoPullRequest {
                repo: "acme/web".into(),
                head: "heiko/feat".into(),
                base: "main".into(),
                mergeable: true,
                push_error: Some("remote rejected lease".into()),
                state: PrState::Opened {
                    number: 2,
                    url: "https://github.com/acme/web/pull/2".into(),
                    checks: Checks::Passed,
                    review: Review::Approved,
                    mergeable: true,
                },
                ..RepoPullRequest::default()
            }],
            ..PullRequest::default()
        };
        let attention = pr.needs_attention().expect("sibling push error");
        assert!(attention.contains("acme/web#2"));
        assert!(attention.contains("remote rejected lease"));
        assert!(!pr.ready_to_merge());

        pr.siblings[0].push_error = None;
        assert_eq!(pr.needs_attention(), None);
        assert!(pr.ready_to_merge());
    }
}

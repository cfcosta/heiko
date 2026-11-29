//! Opening a chat's work as a pull request, and pushing its later
//! commits to it (ADR 0023): the chat's own commits, replayed onto
//! the forge's trunk, go to the pull request's branch through the VCS
//! plugin's push. The forge's plugin opens the pull request, asks for
//! reviews and reports checks.

use heiko_ui_plugin::{
    forge::{Checks as ForgeChecks, OpenPull, Opened},
    pr_draft::{PR_DRAFT, PrDraftCommit, PrDraftInput},
    vcs::After,
};

use super::*;

/// A pull request opened from a run, as far as heiko pushed it.
#[derive(Debug, Clone)]
pub(super) struct OpenPr {
    pub(super) repo: String,
    pub(super) branch: String,
    pub(super) keep_pushing: bool,
    /// The branch's commit on the forge, and the change id of the run's
    /// last commit in it.
    pub(super) head: String,
    pub(super) change: String,
}

impl Host {
    /// Writes a pull request draft from `run`: its commits replayed on
    /// its repository's default branch, its prompt as the title and its
    /// last answer as the description. A main chat has none: it pushes
    /// to the forge itself.
    pub async fn prepare_pull_request(
        &self,
        run: &RunId,
    ) -> anyhow::Result<PullRequest> {
        let forge = self.forge().ok_or_else(no_forge)?;
        if self.is_main(run) {
            anyhow::bail!(
                "main pushes to {name} itself: use Push to {name} instead \
                 of a pull request",
                name = forge.name()
            );
        }
        let slot = self.slot_of_run(run).await?;
        if let Some(error) = self.local_has_no_remote(&slot.name) {
            return Err(error);
        }
        let repo = self.forge_of(&slot.name).ok_or_else(|| {
            anyhow::anyhow!(
                "Pull requests need a repository cloned from {}; {} was not",
                forge.name(),
                slot.name
            )
        })?;
        let repository = slot.repository().await?;
        let remote = self.forge_remote(&slot.name).await?;
        // What the forge's default branch is now, for the replay to go on.
        let _ = repository.update(remote).await;
        let replayed = repository.replay_run(run, None).await?;
        let commits = replayed
            .commits
            .iter()
            .map(|commit| PrCommit {
                title: commit
                    .change
                    .description
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_owned(),
                added: commit.added,
                removed: commit.removed,
            })
            .collect::<Vec<_>>();
        let changed = replayed.changed;
        let base = repository.trunk_name().await?;
        let view = self
            .history()
            .await?
            .into_iter()
            .find(|view| &view.id == run);
        let prompt = view
            .as_ref()
            .and_then(|view| {
                view.items.iter().find_map(|item| match item {
                    crate::view::Item::User(text) => Some(text.clone()),
                    _ => None,
                })
            })
            .unwrap_or_default();
        let answer = view
            .as_ref()
            .and_then(|view| view.last_text().map(str::to_owned))
            .unwrap_or_default();
        let turns = view.as_ref().map_or(0, |view| view.turn);
        let run_title = self.title_of(run).await?;
        let drafter = self
            .slots
            .lock()
            .expect("not poisoned")
            .get(&PR_DRAFT)
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "no plugin fills {}; enable `heiko-pr-draft` to compose \
                     pull request drafts",
                    PR_DRAFT.name()
                )
            })?;
        let composed = drafter
            .draft(PrDraftInput {
                repo: repo.clone(),
                base: base.clone(),
                run_id: run.0.to_string(),
                run_title,
                slug: branch_slug(&prompt),
                prompt,
                answer,
                turns,
                changed,
                commits: commits
                    .iter()
                    .map(|commit| PrDraftCommit {
                        title: commit.title.clone(),
                        added: commit.added,
                        removed: commit.removed,
                    })
                    .collect(),
            })
            .await?;
        let draft = PullRequest {
            repo: repo.clone(),
            head: composed.head,
            base,
            // The replay went through: the commits apply on the forge's
            // branch as it was fetched.
            mergeable: true,
            summary: composed.summary,
            tests: composed.tests,
            title: composed.title,
            body: composed.body,
            commits,
            draft: composed.draft,
            keep_pushing: composed.keep_pushing,
            state: PrState::Draft,
        };
        self.drafts
            .lock()
            .expect("not poisoned")
            .insert(run.clone(), draft.clone());
        Ok(draft)
    }

    /// The draft written for `run`, if any.
    pub fn draft(&self, run: &RunId) -> Option<PullRequest> {
        self.drafts.lock().expect("not poisoned").get(run).cloned()
    }

    /// Pushes the run's commits, replayed on the forge's trunk, to the
    /// draft's branch, and opens the pull request, asking `reviewers` to
    /// review it. Returns it and the branch's commit.
    #[allow(clippy::too_many_arguments)]
    pub async fn create_pull_request(
        &self,
        run: &RunId,
        draft: &PullRequest,
        title: &str,
        body: &str,
        as_draft: bool,
        keep_pushing: bool,
        reviewers: &[String],
    ) -> anyhow::Result<(Opened, String)> {
        let forge = self.forge().ok_or_else(no_forge)?;
        let slot = self.slot_of_run(run).await?;
        let repository = slot.repository().await?;
        let remote = self.forge_remote(&slot.name).await?;
        let replayed = repository.replay_run(run, None).await?;
        let last = replayed.commits.last();
        let copy = last.map(|commit| commit.copy.clone()).unwrap_or_default();
        let change = last
            .map(|commit| commit.change.change_id.clone())
            .unwrap_or_default();
        // Signing on push makes copies of its own: the head is what went.
        let head = repository
            .push_branch(remote, draft.head.clone(), None, copy)
            .await?;
        let opened = forge
            .open_pull(OpenPull {
                repo: draft.repo.clone(),
                title: title.to_owned(),
                body: body.to_owned(),
                head: draft.head.clone(),
                base: draft.base.clone(),
                draft: as_draft,
                reviewers: reviewers.to_vec(),
            })
            .await?;
        self.prs.lock().expect("not poisoned").insert(
            run.clone(),
            OpenPr {
                repo: draft.repo.clone(),
                branch: draft.head.clone(),
                keep_pushing,
                head: head.clone(),
                change,
            },
        );
        Ok((opened, head))
    }

    /// Pushes the commits `run` made since its pull request's last
    /// push, if it has one that keeps pushing: replayed onto the
    /// branch's commit, a fast-forward. Returns whether it pushed.
    pub async fn push_later_commits(
        &self,
        run: &RunId,
    ) -> anyhow::Result<bool> {
        let Some(open) =
            self.prs.lock().expect("not poisoned").get(run).cloned()
        else {
            return Ok(false);
        };
        if !open.keep_pushing {
            return Ok(false);
        }
        let slot = self.slot_of_run(run).await?;
        let repository = slot.repository().await?;
        let remote = self.forge_remote(&slot.name).await?;
        let after = After {
            head: open.head.clone(),
            change_id: open.change.clone(),
        };
        let replayed = repository.replay_run(run, Some(after)).await?;
        let Some(last) = replayed.commits.last() else {
            return Ok(false);
        };
        let head = repository
            .push_branch(
                remote,
                open.branch.clone(),
                Some(open.head.clone()),
                last.copy.clone(),
            )
            .await?;
        let change = last.change.change_id.clone();
        if let Some(open) = self.prs.lock().expect("not poisoned").get_mut(run)
        {
            open.head = head;
            open.change = change;
        }
        Ok(true)
    }

    /// Whether `run` has a pull request that takes its later turns.
    pub fn keeps_pushing(&self, run: &RunId) -> bool {
        self.prs
            .lock()
            .expect("not poisoned")
            .get(run)
            .is_some_and(|open| open.keep_pushing)
    }

    /// How the checks on an opened pull request's head stand.
    pub async fn pull_request_checks(
        &self,
        run: &RunId,
    ) -> anyhow::Result<crate::pull_request::Checks> {
        let open = self
            .prs
            .lock()
            .expect("not poisoned")
            .get(run)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("No pull request for the run"))?;
        let forge = self.forge().ok_or_else(no_forge)?;
        let checks = forge.checks(&open.repo, &open.head).await?;
        Ok(match checks {
            ForgeChecks::Running => crate::pull_request::Checks::Running,
            ForgeChecks::Passed => crate::pull_request::Checks::Passed,
            ForgeChecks::Failed => crate::pull_request::Checks::Failed,
            ForgeChecks::None => crate::pull_request::Checks::None,
        })
    }
}

/// Asks the forge about an opened pull request's checks until they are
/// done, for half an hour at most, and shows each change.
pub(super) async fn watch_checks(
    host: Arc<Host>,
    run: RunId,
    workspace: gpui::WeakEntity<Workspace>,
    cx: &mut gpui::AsyncApp,
) {
    use crate::pull_request::Checks;
    for _ in 0..120 {
        let job = {
            let (checker, run) = (host.clone(), run.clone());
            host.runtime
                .spawn(async move { checker.pull_request_checks(&run).await })
        };
        let Ok(Ok(checks)) = job.await else {
            return;
        };
        let updated = workspace.update(cx, |ws, cx| {
            if let Some(pr) = ws.pull_request(&run).cloned()
                && let PrState::Opened { number, url, .. } = pr.state
            {
                ws.apply(
                    HostUpdate::PullRequestState {
                        run: run.clone(),
                        state: PrState::Opened {
                            number,
                            url,
                            checks,
                        },
                    },
                    cx,
                );
            }
        });
        if updated.is_err() || checks != Checks::Running {
            return;
        }
        cx.background_executor()
            .timer(std::time::Duration::from_secs(15))
            .await;
    }
}

//! Opening a run's work as a pull request, and the code a fork changed.

use super::*;

/// Maximum number of cached branch-comparison diffs held in memory.
pub(super) const MAX_BRANCH_CODE: usize = 16;

impl Workspace {
    /// Caps [`Workspace::branch_code`] before inserting `keep` so long
    /// sessions do not retain unbounded comparison diffs.
    pub(super) fn trim_branch_code(&mut self, keep: &(RunId, RunId)) {
        while self.branch_code.len() >= MAX_BRANCH_CODE
            && !self.branch_code.contains_key(keep)
        {
            let Some(victim) =
                self.branch_code.keys().find(|k| *k != keep).cloned()
            else {
                break;
            };
            self.branch_code.remove(&victim);
        }
    }

    /// The code of a comparison, as the host found it.
    pub fn set_branch_code(
        &mut self,
        main: &RunId,
        fork: &RunId,
        code: CodeState,
        cx: &mut Context<Self>,
    ) {
        let key = (main.clone(), fork.clone());
        self.trim_branch_code(&key);
        self.branch_code.insert(key, code);
        cx.notify();
    }

    pub fn branch_code(
        &self,
        main: &RunId,
        fork: &RunId,
    ) -> Option<&CodeState> {
        self.branch_code.get(&(main.clone(), fork.clone()))
    }

    pub fn pull_request(&self, run: &RunId) -> Option<&PullRequest> {
        self.pull_requests.get(run)
    }

    /// Opens the pull request screen for a run, asking the host for a
    /// draft if there is none yet.
    pub fn open_pull_request(&mut self, run: &RunId, cx: &mut Context<Self>) {
        match self.pull_requests.get(run) {
            Some(pr) => {
                let title = pr.title.clone();
                self.pr_title
                    .update(cx, |input, cx| input.set_text(title, cx));
            }
            None => {
                cx.emit(WorkspaceEvent::PreparePullRequest { run: run.clone() })
            }
        }
        self.navigate(Route::PullRequest(run.clone()), cx);
    }

    /// The draft the host wrote from a run.
    pub fn set_pull_request(
        &mut self,
        run: &RunId,
        pr: PullRequest,
        cx: &mut Context<Self>,
    ) {
        if self.route == Route::PullRequest(run.clone()) {
            let title = pr.title.clone();
            self.pr_title
                .update(cx, |input, cx| input.set_text(title, cx));
        }
        self.pull_requests.insert(run.clone(), pr);
        cx.notify();
    }

    /// What became of a pull request: creating, opened or failed.
    pub fn set_pull_request_state(
        &mut self,
        run: &RunId,
        state: PrState,
        cx: &mut Context<Self>,
    ) {
        if matches!(state, PrState::Failed(_)) {
            self.forget_answer_of(run);
        }
        if let Some(pr) = self.pull_requests.get_mut(run) {
            pr.state = state;
            self.settle_inbox(cx);
            cx.notify();
        } else if matches!(state, PrState::Failed(_))
            && self.route == Route::PullRequest(run.clone())
        {
            // Preparing the draft failed: leave the loading screen only on
            // the device that opened it.
            self.back(cx);
        }
    }

    /// Marks every pull request in `run`'s set as merged and closes the
    /// run with [`Ending::Merged`] (ADR 0077).
    pub fn set_pull_request_merged(
        &mut self,
        run: &RunId,
        prs: usize,
        cx: &mut Context<Self>,
    ) {
        if let Some(pr) = self.pull_requests.get_mut(run) {
            if let Some((number, url)) = pr.state.number_and_url() {
                let url = url.to_owned();
                pr.state = PrState::Merged { number, url };
            }
            for sibling in &mut pr.siblings {
                if let Some((number, url)) = sibling.state.number_and_url() {
                    let url = url.to_owned();
                    sibling.state = PrState::Merged { number, url };
                }
            }
        }
        if let Some(view) = self.runs.iter_mut().find(|view| &view.id == run) {
            view.ending = Some(Ending::Merged { prs });
        }
        self.settle_inbox(cx);
        cx.notify();
    }

    pub fn merge_pull_request(&mut self, run: &RunId, cx: &mut Context<Self>) {
        // Record the Inbox answer BEFORE mutating `pr.state` to `Merging`
        // (which takes `pr-merge:{run}` out of `waiting_in`).
        if let Some(project) = self.run(run).map(|v| self.project_of(v).clone())
        {
            self.answering(
                &project,
                &format!("pr-merge:{run}"),
                crate::inbox::Answer::Said(
                    "You merged the pull requests".into(),
                ),
                cx,
            );
        }
        if let Some(pr) = self.pull_requests.get_mut(run) {
            if let PrState::Opened { number, url, .. } = &pr.state {
                pr.state = PrState::Merging {
                    number: *number,
                    url: url.clone(),
                };
            }
            for sibling in &mut pr.siblings {
                if let PrState::Opened { number, url, .. } = &sibling.state {
                    sibling.state = PrState::Merging {
                        number: *number,
                        url: url.clone(),
                    };
                }
            }
        }
        cx.emit(WorkspaceEvent::MergePullRequest { run: run.clone() });
        cx.notify();
    }

    pub(crate) fn toggle_pr_option(
        &mut self,
        run: &RunId,
        draft: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(pr) = self.pull_requests.get_mut(run) {
            if draft {
                pr.draft = !pr.draft;
            } else {
                pr.keep_pushing = !pr.keep_pushing;
            }
            cx.notify();
        }
    }

    pub fn create_pull_request(&mut self, run: &RunId, cx: &mut Context<Self>) {
        let title = self.pr_title.read(cx).text().trim().to_owned();
        let reviewers: Vec<String> = self
            .reviewers
            .read(cx)
            .text()
            .split([',', ' '])
            .map(|name| name.trim().trim_start_matches('@'))
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect();
        let Some(pr) = self.pull_requests.get(run) else {
            return;
        };
        let total = pr.total_prs();
        let said = match total {
            0 => "You shipped local bookmarks".to_owned(),
            1 => "You opened the pull request".to_owned(),
            n => format!("You opened {n} pull requests"),
        };
        self.answering_run(
            run,
            |rank| {
                (rank == crate::inbox::Rank::Land)
                    .then_some(crate::inbox::Answer::Said(said))
            },
            cx,
        );
        let Some(pr) = self.pull_requests.get_mut(run) else {
            return;
        };
        if !title.is_empty() {
            pr.title = title;
        }
        pr.state = PrState::Creating;
        let event = WorkspaceEvent::CreatePullRequest {
            run: run.clone(),
            title: pr.title.clone(),
            body: pr.body.clone(),
            draft: pr.draft,
            keep_pushing: pr.keep_pushing,
            reviewers,
            sibling_edits: Vec::new(),
        };
        cx.emit(event);
        cx.notify();
    }
}

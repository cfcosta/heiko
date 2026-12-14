//! Bounded read-only host projection for Review & ship (issue #356).

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_client::review_status::{
    Action,
    Binding,
    CommitItem,
    Freshness,
    Link,
    MAX_BLOCKERS,
    MAX_COMMITS,
    MAX_REPOS,
    MAX_VALIDATIONS,
    RepoStatus,
    ValidationItem,
    View,
    is_safe_external_url,
};
use heiko_ui_state::{
    pull_request::{Checks, PrCommit, PrState, PullRequest, Review, Revisions},
    route::Route,
    ship::{
        Freshness as ShipFreshness,
        STEPS,
        ShipIntent,
        Stage,
        ValidationKind,
        short,
    },
    view::RunView,
    workspace::headless::HeadlessWorkspace,
};

use super::{canonical_digest as digest, display_capped as display};
use crate::state::{DesktopAction, RuneShellState, ShellLayout};

pub(super) const CONTROLS_SLOT: &str = "native/review-ship-controls";

#[derive(PartialEq)]
pub(super) struct ReviewStatus {
    pub(super) run_id: RunId,
    pub(super) view: View,
    safe_urls: BTreeMap<String, String>,
}

fn stage_key(stage: Stage) -> &'static str {
    match stage {
        Stage::Working => "working",
        Stage::Review => "review",
        Stage::Writing => "writing",
        Stage::Draft => "draft",
        Stage::Outdated => "outdated",
        Stage::Opening => "opening",
        Stage::InReview => "in_review",
        Stage::Ready => "ready",
        Stage::Merging => "merging",
        Stage::Merged => "merged",
        Stage::Closed => "closed",
        Stage::Failed => "failed",
    }
}

fn review_label(review: Review) -> &'static str {
    match review {
        Review::None => "Review: none",
        Review::Pending => "Review: pending",
        Review::Approved => "Review: approved",
        Review::ChangesRequested => "Review: changes requested",
    }
}

pub(super) fn pr_state_label(state: &PrState) -> String {
    match state {
        PrState::Draft => "Draft".to_owned(),
        PrState::Creating => "Opening...".to_owned(),
        PrState::Opened { number, .. } => format!("Open #{number}"),
        PrState::Merging { number, .. } => format!("Merging #{number}"),
        PrState::Merged { number, .. } => format!("Merged #{number}"),
        PrState::Closed { number, .. } => format!("Closed #{number}"),
        PrState::Failed(msg) => format!("Failed: {}", display(msg, 120)),
    }
}

pub(super) fn format_ship_error(error: Option<&str>) -> Option<String> {
    error.filter(|e| !e.is_empty()).map(|e| display(e, 320))
}

pub(super) fn head_revision_for(
    run: Option<&RunView>,
    repo: &str,
    name: &str,
) -> Option<String> {
    run.and_then(|r| r.heads.get(name).or_else(|| r.heads.get(repo)).cloned())
}

fn checks_outcome_label(checks: Checks) -> &'static str {
    match checks {
        Checks::Running => "running",
        Checks::Passed => "passed",
        Checks::Failed => "failed",
        Checks::None => "none",
    }
}

pub(super) struct PrRepoEntry<'a> {
    pub(super) repo: &'a str,
    pub(super) name: &'a str,
    pub(super) head: &'a str,
    pub(super) base: &'a str,
    pub(super) title: &'a str,
    pub(super) body: &'a str,
    pub(super) state: &'a PrState,
    pub(super) revisions: &'a Revisions,
    pub(super) commits: &'a [PrCommit],
}

pub(super) fn collect_pr_repos(
    pr: &PullRequest,
    max_repos: usize,
) -> Vec<PrRepoEntry<'_>> {
    let mut entries = Vec::new();
    if !pr.repo.is_empty() && entries.len() < max_repos {
        entries.push(PrRepoEntry {
            repo: pr.repo.as_str(),
            name: if pr.repo_name.is_empty() {
                pr.repo.as_str()
            } else {
                pr.repo_name.as_str()
            },
            head: pr.head.as_str(),
            base: pr.base.as_str(),
            title: pr.title.as_str(),
            body: pr.body.as_str(),
            state: &pr.state,
            revisions: &pr.revisions,
            commits: &pr.commits,
        });
    }
    for sib in &pr.siblings {
        if entries.len() >= max_repos {
            break;
        }
        entries.push(PrRepoEntry {
            repo: sib.repo.as_str(),
            name: if sib.repo_name.is_empty() {
                sib.repo.as_str()
            } else {
                sib.repo_name.as_str()
            },
            head: sib.head.as_str(),
            base: sib.base.as_str(),
            title: sib.title.as_str(),
            body: sib.body.as_str(),
            state: &sib.state,
            revisions: &sib.revisions,
            commits: &sib.commits,
        });
    }
    entries
}

impl ReviewStatus {
    pub(super) fn capture(
        workspace: &HeadlessWorkspace,
        selected_repo: Option<(&RunId, &str)>,
        has_native_diff: bool,
    ) -> Option<Self> {
        let Route::PullRequest(run_id) = workspace.route() else {
            return None;
        };
        let run_id = run_id.clone();
        let run = workspace.synced.runs.iter().find(|r| r.id == run_id);
        let pr = workspace.synced.pull_requests.get(&run_id);
        let ship = workspace.review_ship(&run_id);

        let title_raw = pr
            .map(|p| p.title.as_str())
            .filter(|t| !t.is_empty())
            .or_else(|| run.map(|r| r.title.as_str()))
            .filter(|t| !t.is_empty())
            .unwrap_or("Run");
        let title = display(title_raw, 200);
        let summary = pr
            .map(|p| p.summary.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| display(s, 320));

        let raw_repos = pr
            .map(|p| collect_pr_repos(p, MAX_REPOS))
            .unwrap_or_default();
        let requested_repo = selected_repo
            .filter(|(id, _)| *id == &run_id)
            .map(|(_, repo)| repo);
        let chosen_repo = requested_repo
            .filter(|wanted| {
                raw_repos.iter().any(|entry| entry.repo == *wanted)
            })
            .map(str::to_owned)
            .or_else(|| raw_repos.first().map(|entry| entry.repo.to_owned()));

        let mut safe_urls = BTreeMap::new();
        let mut repos = Vec::with_capacity(raw_repos.len());
        let mut commits = Vec::new();
        let mut active_review = None;

        for entry in &raw_repos {
            let selected = chosen_repo.as_deref() == Some(entry.repo);
            let link = entry.state.number_and_url().and_then(|(_, url)| {
                is_safe_external_url(url).then(|| {
                    safe_urls.insert(entry.repo.to_owned(), url.to_owned());
                    Link {
                        label: "Open on GitHub".to_owned(),
                        target: url.to_owned(),
                    }
                })
            });
            let head_revision = head_revision_for(run, entry.repo, entry.name);
            if selected {
                commits = entry
                    .commits
                    .iter()
                    .take(MAX_COMMITS)
                    .map(|c| CommitItem {
                        title: display(&c.title, 200),
                        added: c.added,
                        removed: c.removed,
                    })
                    .collect();
                if let PrState::Opened { review, .. } = entry.state {
                    active_review = Some(review_label(*review).to_owned());
                }
            }
            repos.push(RepoStatus {
                repo: entry.repo.to_owned(),
                name: display(entry.name, 120),
                head_branch: display(entry.head, 120),
                base_branch: display(entry.base, 120),
                state_label: pr_state_label(entry.state),
                selected,
                revision: entry.revisions.revision.clone(),
                pushed: entry.revisions.pushed.clone(),
                head_revision,
                link,
            });
        }

        if active_review.is_none()
            && let Some(pr) = pr
            && let PrState::Opened { review, .. } = &pr.state
        {
            active_review = Some(review_label(*review).to_owned());
        }

        let validations: Vec<ValidationItem> = ship
            .validations
            .iter()
            .take(MAX_VALIDATIONS)
            .map(|v| {
                let outcome = match v.kind {
                    ValidationKind::Tests => {
                        display(v.summary.as_deref().unwrap_or(""), 160)
                    }
                    ValidationKind::Checks => {
                        checks_outcome_label(v.outcome).to_owned()
                    }
                };
                let on_short = v
                    .on
                    .as_deref()
                    .map_or_else(|| "-".to_owned(), |r| short(r).to_owned());
                let freshness = match &v.freshness {
                    ShipFreshness::Current => Freshness::Current {},
                    ShipFreshness::Stale { now } => Freshness::Stale {
                        now_revision: now.clone(),
                        now_short: short(now).to_owned(),
                    },
                    ShipFreshness::Unknown => Freshness::Unknown {},
                };
                ValidationItem {
                    repo: display(&v.repo, 120),
                    kind: v.kind.label().to_owned(),
                    outcome,
                    on_revision: v.on.clone(),
                    on_short,
                    freshness,
                    vouches: v.vouches(),
                }
            })
            .collect();

        let blockers: Vec<String> = ship
            .blockers
            .iter()
            .take(MAX_BLOCKERS)
            .map(|b| display(b, 320))
            .collect();
        let behind: Vec<String> = ship
            .behind
            .iter()
            .take(MAX_REPOS)
            .map(|r| display(r, 120))
            .collect();
        let error = format_ship_error(ship.error.as_deref());
        let has_native_controls = ship.actions.iter().any(|intent| {
            !matches!(
                intent,
                heiko_ui_state::ship::ShipIntent::Write
                    | heiko_ui_state::ship::ShipIntent::Open
                    | heiko_ui_state::ship::ShipIntent::Merge
            )
        });
        let diff_slot =
            has_native_diff.then(|| super::native_diff::SLOT.to_owned());
        let stage = ship.stage.label().to_owned();
        let stage_key = stage_key(ship.stage).to_owned();
        let step = ship.stage.step();
        let steps: Vec<String> =
            STEPS.iter().map(|s| (*s).to_owned()).collect();

        let revision = digest((
            run_id.0.as_ref(),
            &title,
            &summary,
            &stage_key,
            step,
            &active_review,
            &error,
            &blockers,
            &behind,
            &chosen_repo,
            &repos,
            &validations,
            &commits,
            has_native_controls,
            &diff_slot,
        ));

        let view = View {
            run: run_id.0.to_string(),
            revision,
            title,
            summary,
            stage,
            stage_key,
            step,
            steps,
            review_label: active_review,
            error,
            blockers,
            behind,
            selected_repo: chosen_repo,
            repos,
            validations,
            commits,
            has_native_controls,
            diff_slot,
        };

        Some(Self {
            run_id,
            view,
            safe_urls,
        })
    }

    pub(super) fn draw_controls(
        &self,
        state: &RuneShellState,
        layout: ShellLayout,
        theme: &heiko_ui_kit_rune::theme::Theme,
    ) -> Option<rune::El> {
        if !self.view.has_native_controls {
            return None;
        }
        pull_request_mutation_controls(state, &self.run_id, layout, theme)
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(
        self,
        state: &mut RuneShellState,
        binding: &Binding,
        selected_repo: &mut Option<(RunId, String)>,
    ) {
        match &binding.action {
            Action::SelectRepo { repo, .. } => {
                *selected_repo = Some((self.run_id, repo.clone()));
            }
            Action::OpenLink { repo } => {
                if let Some(url) = self.safe_urls.get(repo) {
                    state.push_desktop_action(DesktopAction::OpenUrl(
                        url.clone(),
                    ));
                }
            }
            Action::BackToRun {} => {
                state.navigate_workspace(Route::Run(self.run_id));
            }
        }
    }
}

fn button_size(layout: ShellLayout) -> heiko_ui_kit_rune::pieces::BtnSize {
    if layout.is_phone() {
        heiko_ui_kit_rune::pieces::BtnSize::Touch
    } else {
        heiko_ui_kit_rune::pieces::BtnSize::Medium
    }
}

fn action_bar(layout: ShellLayout, buttons: Vec<rune::El>) -> rune::El {
    use heiko_ui_kit_rune::theme::sp;
    use rune::{col, row};

    if layout.is_phone() {
        let mut stack = col().w_full().min_w(0.0).gap(sp(2.0));
        for btn in buttons {
            stack = stack.child(btn.w_full());
        }
        stack
    } else {
        let mut bar = row().w_full().min_w(0.0).gap(sp(2.0)).center_y();
        for btn in buttons {
            bar = bar.child(btn);
        }
        bar
    }
}

fn ship_button(
    run_id: &RunId,
    intent: ShipIntent,
    stage: Stage,
    primary: bool,
    sz: heiko_ui_kit_rune::pieces::BtnSize,
    t: &heiko_ui_kit_rune::theme::Theme,
) -> rune::El {
    use heiko_ui_kit_rune::pieces::{self, BtnKind};

    let key = match intent {
        ShipIntent::Write => "ship-write",
        ShipIntent::Open => "ship-open",
        ShipIntent::Merge => "ship-merge",
    };
    let kind = if primary {
        BtnKind::Primary
    } else {
        BtnKind::Secondary
    };
    let run = run_id.clone();
    pieces::btn(intent.label(stage), kind, sz, t)
        .key(key)
        .focusable(true)
        .on_press(move |state: &mut RuneShellState| {
            state.update_workspace(|ws| ((), ws.ship(&run, intent)));
        })
}

fn pull_request_mutation_controls(
    s: &RuneShellState,
    run_id: &RunId,
    layout: ShellLayout,
    t: &heiko_ui_kit_rune::theme::Theme,
) -> Option<rune::El> {
    use heiko_ui_kit_rune::theme::sp;
    use rune::col;

    let view = s.with_workspace(|ws| ws.review_ship(run_id));
    let sz = button_size(layout);
    let buttons: Vec<rune::El> = view
        .actions
        .iter()
        .copied()
        .filter(|intent| {
            !matches!(intent, ShipIntent::Write | ShipIntent::Merge)
        })
        .enumerate()
        .map(|(n, intent)| {
            ship_button(run_id, intent, view.stage, n == 0, sz, t)
        })
        .collect();

    if buttons.is_empty() {
        return None;
    }

    Some(
        col()
            .key("review-ship-controls")
            .w_full()
            .min_w(0.0)
            .gap(sp(3.0))
            .child(action_bar(layout, buttons)),
    )
}

//! Derive both the visible actions and their admitted workspace events from
//! one review. The client can echo a version, never supply a branch or SHA.

use heiko_agent::tool::RunId;
use heiko_ui_client::bridge::state::review::{
    ChangeCard,
    ReviewAction,
    ReviewChromeBadge,
    ReviewCommitRow,
    ReviewStatusState,
    ReviewValidationRow,
    ValidationFreshness,
};
use heiko_ui_state::{
    pull_request::{
        ChangeReview,
        Checks,
        DraftId,
        MergeTarget,
        PrState,
        Publish,
        Review,
    },
    route::Route,
    view::RunView,
    workspace::{HostCommand, WorkspaceEvent, headless::HeadlessWorkspace},
};
use serde_json::{Map, Value};

use super::insert_view;
use crate::{
    shell::luau_root::{canonical_digest as digest, display_capped as display},
    state::{PrInput, RuneShellState, ShipRequest},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Working,
    Review,
    Writing,
    Draft,
    Outdated,
    Opening,
    Updating,
    InReview,
    Ready,
    Merging,
    Merged,
    Closed,
    Failed,
    Bookmarked,
    FollowUp,
    Publishing,
}

impl Stage {
    fn meta(self) -> (&'static str, &'static str, usize) {
        match self {
            Self::Working => ("Working", "working", 0),
            Self::Review => ("Ready for review", "review", 0),
            Self::Writing => ("Writing", "writing", 0),
            Self::Draft => ("Draft", "draft", 1),
            Self::Outdated => ("Draft out of date", "outdated", 0),
            Self::Opening => ("Opening", "opening", 1),
            Self::Updating => ("Pushing update", "updating", 2),
            Self::InReview => ("In review", "in_review", 2),
            Self::Ready => ("Ready to merge", "ready", 3),
            Self::Merging => ("Merging", "merging", 3),
            Self::Merged => ("Merged", "merged", 4),
            Self::Closed => ("Closed", "closed", 2),
            Self::Bookmarked => ("Bookmark saved", "bookmarked", 2),
            Self::Publishing => ("Submission saved", "publishing", 1),
            Self::FollowUp => ("Merged with local changes", "follow_up", 0),
            Self::Failed => ("Failed", "failed", 0),
        }
    }
}

fn short(revision: &str) -> &str {
    revision.get(..8).unwrap_or(revision)
}
fn review_label(review: Review) -> &'static str {
    match review {
        Review::None => "Review: none",
        Review::Pending => "Review: pending",
        Review::Approved => "Review: approved",
        Review::ChangesRequested => "Review: changes requested",
    }
}

pub(crate) fn can_start_review(run: &RunView) -> bool {
    run.checkout.is_some() && !run.status.is_live() && run.ending.is_none()
}

pub(in crate::shell::luau_root) fn offers_review(
    run: &RunView,
    review: Option<&ChangeReview>,
) -> bool {
    review.is_some() || can_start_review(run)
}

pub(in crate::shell::luau_root) fn review_chrome(
    run: &RunView,
    review: Option<&ChangeReview>,
    request: Option<&ShipRequest>,
) -> Option<ReviewChromeBadge> {
    offers_review(run, review).then(|| {
        let stage = stage(run, review, request);
        let unpushed = match review {
            Some(ChangeReview::Draft(p) | ChangeReview::Publishing(p)) => {
                p.commits.len().try_into().unwrap_or(u32::MAX)
            }
            Some(ChangeReview::Pull(p)) => u32::from(
                run.revision.as_deref().is_some_and(|rev| rev != p.revision),
            ),
            _ => 0,
        };
        ReviewChromeBadge {
            stage: stage.meta().0,
            unpushed,
        }
    })
}

fn stage(
    run: &RunView,
    review: Option<&ChangeReview>,
    request: Option<&ShipRequest>,
) -> Stage {
    match request {
        Some(ShipRequest::Writing) => return Stage::Writing,
        Some(ShipRequest::Opening) => return Stage::Opening,
        Some(ShipRequest::Updating { .. }) => return Stage::Updating,
        Some(ShipRequest::Merging) => return Stage::Merging,
        Some(ShipRequest::Failed(_)) | None => {}
    }
    let current =
        review.is_some_and(|r| run.revision.as_deref() == Some(r.revision()));
    match review {
        None if run.status.is_live() => Stage::Working,
        None if request.is_some() => Stage::Failed,
        None => Stage::Review,
        Some(ChangeReview::Local(_) | ChangeReview::Draft(_)) => {
            if current {
                Stage::Draft
            } else {
                Stage::Outdated
            }
        }
        Some(ChangeReview::Publishing(_)) => Stage::Publishing,
        Some(ChangeReview::Bookmarked(_)) => Stage::Bookmarked,
        Some(ChangeReview::Pull(p)) => match p.state {
            PrState::Closed => Stage::Closed,
            PrState::Merged => Stage::Merged,
            PrState::FollowUp => Stage::FollowUp,
            PrState::Open { .. }
                if current && !run.status.is_live() && p.ready_to_merge() =>
            {
                Stage::Ready
            }
            PrState::Open { .. } => Stage::InReview,
        },
    }
}

struct Screen<'a> {
    run: &'a RunView,
    review: Option<&'a ChangeReview>,
    error: Option<&'a str>,
    stage: Stage,
}

#[derive(serde::Serialize)]
enum Action {
    Prepare,
    SetAutomaticPush(bool),
    Publish(Publish),
    Merge(MergeTarget),
}

impl Action {
    fn describe(&self, screen: &Screen<'_>) -> ReviewAction {
        let (key, label) = match self {
            Self::Prepare => (
                "review-draft-write",
                match screen.stage {
                    Stage::FollowUp => "Prepare follow-up",
                    Stage::Draft | Stage::Outdated => "Rewrite draft",
                    _ => "Prepare review",
                },
            ),
            Self::SetAutomaticPush(enabled) => (
                "ship-auto-push",
                if *enabled {
                    "Turn on auto-push"
                } else {
                    "Turn off auto-push"
                },
            ),
            Self::Publish(Publish::Open(_)) => {
                ("ship-open", "Open pull request")
            }
            Self::Publish(Publish::Update { .. }) => {
                ("ship-update", "Push update")
            }
            Self::Publish(Publish::Reconcile(_)) => {
                ("ship-retry", "Resume submission")
            }
            Self::Publish(Publish::Bookmark(_)) => {
                ("ship-bookmark", "Save bookmark")
            }
            Self::Merge(_) => ("ship-merge", "Merge pull request"),
        };
        let version = digest((
            &screen.run.id.0,
            &screen.run.revision,
            screen.review.map(ChangeReview::id),
            self,
        ));
        ReviewAction {
            key,
            label,
            version,
        }
    }

    fn apply(self, state: &mut RuneShellState, run: RunId) {
        let (request, command) = match self {
            Self::SetAutomaticPush(enabled) => {
                if let Some((key, original)) = editable(state) {
                    state
                        .pr_inputs
                        .entry(key)
                        .or_insert(original)
                        .keep_pushing = enabled;
                }
                return;
            }
            Self::Prepare => (
                ShipRequest::Writing,
                HostCommand::PrepareReview { run: run.clone() },
            ),
            Self::Publish(request) => {
                let pending = match &request {
                    Publish::Update { id, revision, .. } => {
                        ShipRequest::Updating {
                            id: *id,
                            revision: revision.clone(),
                        }
                    }
                    _ => ShipRequest::Opening,
                };
                (
                    pending,
                    HostCommand::Publish {
                        run: run.clone(),
                        request,
                    },
                )
            }
            Self::Merge(target) => (
                ShipRequest::Merging,
                HostCommand::MergePullRequest {
                    run: run.clone(),
                    target,
                },
            ),
        };
        state.ship_requests.insert(run, request);
        state
            .pending_workspace_events
            .push(WorkspaceEvent::Command(command));
    }
}

impl<'a> Screen<'a> {
    fn current(
        ws: &'a HeadlessWorkspace,
        state: &'a RuneShellState,
    ) -> Option<Self> {
        let Route::PullRequest(id) = ws.route() else {
            return None;
        };
        let run = ws.synced.runs.iter().find(|r| &r.id == id)?;
        let review = ws.synced.reviews.get(id);
        let request = state.ship_requests.get(id);
        let error = match request {
            Some(ShipRequest::Failed(e)) => Some(e.as_str()),
            _ => None,
        };
        Some(Self {
            run,
            review,
            error,
            stage: stage(run, review, request),
        })
    }

    fn editable(&self) -> bool {
        self.stage == Stage::Draft
            && !self.run.status.is_live()
            && matches!(self.review, Some(ChangeReview::Draft(_)))
    }

    fn link(&self) -> Option<&str> {
        use heiko_ui_tree_rune::prose::LinkTarget;
        match LinkTarget::parse(self.review?.pull()?.pull.url.as_str())? {
            LinkTarget::Web(href) => Some(href),
            LinkTarget::Mail(_) => None,
        }
    }

    fn actions(&self, state: &RuneShellState) -> Vec<Action> {
        if self.run.status.is_live()
            || self.run.checkout.is_none()
            || self.run.ending.is_some()
        {
            return Vec::new();
        }
        let mut actions = Vec::new();
        if matches!(
            self.stage,
            Stage::Review
                | Stage::Failed
                | Stage::Outdated
                | Stage::Draft
                | Stage::FollowUp
        ) {
            actions.push(Action::Prepare);
        }
        match self.stage {
            Stage::Draft | Stage::Publishing => {
                if let Some(mut request) =
                    self.review.and_then(ChangeReview::publish)
                {
                    if let Publish::Open(submission) = &mut request {
                        if let Some(input) = state
                            .pr_inputs
                            .get(&(self.run.id.clone(), submission.id))
                        {
                            submission.title.clone_from(&input.title.text);
                            submission.body.clone_from(&input.body.text);
                            submission.keep_pushing = input.keep_pushing;
                        }
                        actions.push(Action::SetAutomaticPush(
                            !submission.keep_pushing,
                        ));
                        if submission.title.trim().is_empty() {
                            return actions;
                        }
                    }
                    actions.push(Action::Publish(request));
                }
            }
            Stage::InReview => {
                if let Some(request) = self
                    .run
                    .revision
                    .as_deref()
                    .and_then(|rev| self.review?.update(rev))
                {
                    actions.push(Action::Publish(request));
                }
            }
            Stage::Ready => {
                if let Some(pull) = self.review.and_then(ChangeReview::pull) {
                    actions.push(Action::Merge(pull.target()));
                }
            }
            _ => {}
        }
        actions
    }

    fn status(&self, state: &RuneShellState) -> ReviewStatusState {
        let (stage, stage_key, step) = self.stage.meta();
        let local = matches!(
            self.review,
            Some(ChangeReview::Local(_) | ChangeReview::Bookmarked(_))
        );
        let change = self.review.map(|r| {
            let (branch, base, title, body) = match r {
                ChangeReview::Local(l) | ChangeReview::Bookmarked(l) => {
                    (&l.bookmark, None, &l.title, &l.body)
                }
                ChangeReview::Draft(p)
                | ChangeReview::Publishing(p)
                | ChangeReview::Pull(
                    heiko_ui_state::pull_request::PullRequest {
                        proposal: p,
                        ..
                    },
                ) => {
                    (&p.branch, Some(display(&p.base, 120)), &p.title, &p.body)
                }
            };
            let edit = state.pr_inputs.get(&(self.run.id.clone(), r.id()));
            ChangeCard {
                name: display(r.label(), 120),
                branch: display(branch, 120),
                base,
                title: edit.map_or(title, |input| &input.title.text).clone(),
                body: edit.map_or(body, |input| &input.body.text).clone(),
                keep_pushing: match self.stage {
                    Stage::Closed | Stage::Merged | Stage::FollowUp => None,
                    _ => r.proposal().map(|p| {
                        edit.map_or(p.keep_pushing, |input| input.keep_pushing)
                    }),
                },
            }
        });
        let mut blockers = Vec::new();
        if self.run.status.is_live() {
            blockers.push("The session is still working".to_owned());
        }
        match self.stage{
            Stage::Outdated=>blockers.push("Prepare a new review for the current revision.".into()),
            Stage::FollowUp=>blockers.push("The pull request merged before all local changes were pushed.".into()),
            Stage::Publishing=>blockers.push("Resume the saved submission to check whether it reached the forge.".into()),
            Stage::Draft if change.as_ref().is_some_and(|c|!local && c.title.trim().is_empty())=>blockers.push("Enter a title to open this pull request.".into()),
            _=>{}
        }
        let mut validations = Vec::new();
        let mut commits = Vec::new();
        if let Some(p) = self.review.and_then(ChangeReview::proposal) {
            commits = p
                .commits
                .iter()
                .take(64)
                .map(|c| ReviewCommitRow {
                    title: display(&c.title, 160),
                    added: c.added,
                    removed: c.removed,
                })
                .collect();
            if let Some(tests) = p.tests.as_deref().filter(|t| !t.is_empty()) {
                validations.push(validation(
                    "Tests",
                    tests,
                    Some(&p.revision),
                    self.run.revision.as_deref(),
                ));
            }
        }
        let mut review_label_text = None;
        if let Some(p) = self.review.and_then(ChangeReview::pull)
            && let PrState::Open {
                checks,
                review,
                draft,
                checks_on,
                ..
            } = &p.state
        {
            review_label_text = Some(review_label(*review));
            let on = checks_on.as_deref();
            validations.push(validation(
                "Checks",
                checks.label(),
                on,
                Some(&p.head),
            ));
            if self.stage != Stage::Updating {
                match self.run.revision.as_deref() {
                    Some(revision) if revision != p.revision => {
                        blockers.push(format!(
                            "Local revision {revision} has not been pushed."
                        ))
                    }
                    None => blockers.push("Local revision unknown.".to_owned()),
                    _ => {}
                }
            }
            if let Some(attention) = p.needs_attention() {
                blockers.push(display(&attention, 320));
            }
            if *draft {
                blockers.push("Still a draft on the forge".into());
            }
            if on != Some(p.head.as_str()) {
                blockers
                    .push(format!("Waiting for checks on {}", short(&p.head)));
            } else if *checks == Checks::Running {
                blockers.push("Checks running".into());
            }
        }
        ReviewStatusState {
            run: self.run.id.0.to_string(),
            title: display(&self.run.title, 200),
            stage,
            stage_key,
            step,
            steps: if local {
                &["Review", "Bookmark"]
            } else {
                &["Review", "Open", "Checks", "Merge"]
            },
            review_label: review_label_text,
            error: self.error.map(|e| display(e, 640)),
            blockers,
            change,
            editable: self.editable(),
            has_link: self.link().is_some(),
            validations,
            commits,
            actions: self
                .actions(state)
                .iter()
                .map(|a| a.describe(self))
                .collect(),
        }
    }
}

fn validation(
    kind: &'static str,
    outcome: &str,
    on: Option<&str>,
    now: Option<&str>,
) -> ReviewValidationRow {
    let freshness = match (on, now) {
        (Some(on), Some(now)) if on == now => ValidationFreshness::Current,
        (Some(_), Some(now)) => ValidationFreshness::Stale {
            now_short: short(now).to_owned(),
        },
        _ => ValidationFreshness::Unknown,
    };
    ReviewValidationRow {
        kind,
        outcome: display(outcome, 160),
        on_short: on.map_or("-", short).to_owned(),
        freshness,
    }
}

pub(super) fn insert(map: &mut Map<String, Value>, state: &RuneShellState) {
    if let Some(view) = state
        .with_workspace(|ws| Some(Screen::current(ws, state)?.status(state)))
    {
        insert_view(map, "review_status", view);
    }
}

pub(in crate::shell::luau_root) fn editable(
    state: &RuneShellState,
) -> Option<((RunId, DraftId), PrInput)> {
    state.with_workspace(|ws| {
        let screen = Screen::current(ws, state)?;
        if !screen.editable() {
            return None;
        }
        let p = screen.review?.proposal()?;
        Some((
            (screen.run.id.clone(), p.id),
            PrInput {
                title: rune::TextEdit::new(p.title.clone()),
                body: rune::TextEdit::new(p.body.clone()),
                keep_pushing: p.keep_pushing,
            },
        ))
    })
}

pub(in crate::shell::luau_root) fn link(
    state: &RuneShellState,
    run: &str,
) -> Option<String> {
    state.with_workspace(|ws| {
        let screen = Screen::current(ws, state)?;
        (screen.run.id.0.as_ref() == run).then_some(screen.link()?.to_owned())
    })
}

pub(in crate::shell::luau_root) fn submit(
    state: &mut RuneShellState,
    run: &str,
    version: &str,
) {
    let choice = state.with_workspace(|ws| {
        let screen = Screen::current(ws, state)?;
        if screen.run.id.0.as_ref() != run {
            return None;
        }
        let action = screen
            .actions(state)
            .into_iter()
            .find(|a| a.describe(&screen).version == version)?;
        Some((screen.run.id.clone(), action))
    });
    if let Some((id, action)) = choice {
        action.apply(state, id);
    }
}

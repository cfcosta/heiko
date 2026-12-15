//! Review & ship (ADR 0082): where a finished run's work stands on its way
//! to `main`, from review through the pull request set to merge, and the
//! validation that vouches for it, each bound to the revision it ran on.
//!
//! [`review_ship`] derives the screen's whole state from what the host
//! said (the run, with its heads, and its [`PullRequest`]) and this
//! device's [`ShipFlow`]: the request it sent and has no answer to yet,
//! and the last error. [`ShipFlows::request`] is the one way the screen
//! asks the host for a step, so an action is sent at most once per answer
//! and only while the stage offers it.

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use serde::{Deserialize, Serialize};

use crate::{
    pull_request::{Checks, PrDraftEdit, PrState, PullRequest, Revisions},
    update::HostUpdate,
    view::{Ending, Origin, RunView},
    workspace::WorkspaceEvent,
};

/// The steps the screen names, in order: [`Stage::step`] says which one
/// a stage is at.
pub const STEPS: [&str; 4] = ["Review", "Open", "Checks", "Merge"];

/// Where a run's work stands on its way to `main`.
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
pub enum Stage {
    /// The run is going: nothing to ship yet.
    #[n(0)]
    Working,
    /// Finished, with no pull request written.
    #[n(1)]
    Review,
    /// The host is writing the pull request.
    #[n(2)]
    Writing,
    /// A pull request is written and matches the run.
    #[n(3)]
    Draft,
    /// The run moved on after its draft was written.
    #[n(4)]
    Outdated,
    /// The host is pushing the branches and opening the pull requests.
    #[n(5)]
    Opening,
    /// Open on the forge, with something left before it can merge.
    #[n(6)]
    InReview,
    /// Open, green on the revision it carries, and the run has nothing
    /// newer: it can merge.
    #[n(7)]
    Ready,
    /// The host is merging the set.
    #[n(8)]
    Merging,
    /// Every pull request in the set merged.
    #[n(9)]
    Merged,
    /// Closed on the forge without merging.
    #[n(10)]
    Closed,
    /// Writing or opening failed.
    #[n(11)]
    Failed,
}

impl Stage {
    pub fn label(self) -> &'static str {
        match self {
            Self::Working => "Working",
            Self::Review => "Ready for review",
            Self::Writing => "Writing",
            Self::Draft => "Draft",
            Self::Outdated => "Draft out of date",
            Self::Opening => "Opening",
            Self::InReview => "In review",
            Self::Ready => "Ready to merge",
            Self::Merging => "Merging",
            Self::Merged => "Merged",
            Self::Closed => "Closed",
            Self::Failed => "Failed",
        }
    }

    /// The index into [`STEPS`] the stage is at; [`STEPS`]'s length once
    /// merged.
    pub fn step(self) -> usize {
        match self {
            Self::Working
            | Self::Review
            | Self::Writing
            | Self::Outdated
            | Self::Failed => 0,
            Self::Draft | Self::Opening => 1,
            Self::InReview | Self::Closed => 2,
            Self::Ready | Self::Merging => 3,
            Self::Merged => STEPS.len(),
        }
    }
}

/// A step the person asks the host for.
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
pub enum ShipIntent {
    /// Write (or write again) the pull request from the run.
    #[n(0)]
    Write,
    /// Push the branches and open the pull request set.
    #[n(1)]
    Open,
    /// Merge the set on the forge.
    #[n(2)]
    Merge,
}

impl ShipIntent {
    pub fn label(self, stage: Stage) -> &'static str {
        match (self, stage) {
            (Self::Write, Stage::Draft | Stage::Outdated | Stage::Failed) => {
                "Write again"
            }
            (Self::Write, _) => "Write pull request",
            (Self::Open, _) => "Open pull request",
            (Self::Merge, _) => "Merge",
        }
    }
}

/// A request sent to the host and not answered yet.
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
pub enum Pending {
    #[n(0)]
    Writing,
    #[n(1)]
    Opening,
    #[n(2)]
    Merging,
}

/// This device's side of one run's shipping.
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
pub struct ShipFlow {
    #[n(0)]
    pub pending: Option<Pending>,
    /// Why the last request failed, until the next one.
    #[n(1)]
    pub error: Option<String>,
    /// The person's edits of the draft's titles and descriptions, by
    /// repository, until it opens (issue #104): opening sends these.
    #[n(2)]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edits: Vec<PrDraftEdit>,
}

/// `repo`'s title and description as drafted in `pr`.
fn drafted<'a>(pr: &'a PullRequest, repo: &str) -> Option<(&'a str, &'a str)> {
    if pr.repo == repo {
        return Some((pr.title.as_str(), pr.body.as_str()));
    }
    pr.siblings
        .iter()
        .find(|sib| sib.repo == repo)
        .map(|sib| (sib.title.as_str(), sib.body.as_str()))
}

/// Every run's [`ShipFlow`] that holds something.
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
pub struct ShipFlows {
    #[n(0)]
    entries: BTreeMap<RunId, ShipFlow>,
}

impl ShipFlows {
    pub fn get(&self, run: &RunId) -> Option<&ShipFlow> {
        self.entries.get(run)
    }

    /// `repo`'s title and description in `run`'s set `pr` as opening
    /// will send them: the person's edit, else the draft (issue #104).
    pub fn text<'a>(
        &'a self,
        run: &RunId,
        pr: &'a PullRequest,
        repo: &str,
    ) -> Option<(&'a str, &'a str)> {
        let edit = self
            .entries
            .get(run)
            .and_then(|flow| flow.edits.iter().find(|e| e.repo == repo));
        match edit {
            Some(edit) => Some((edit.title.as_str(), edit.body.as_str())),
            None => drafted(pr, repo),
        }
    }

    /// Edits `repo`'s title and description in `run`'s set `pr` (issue
    /// #104). An edit back to the draft is no edit; a repository the set
    /// does not hold is ignored.
    pub fn edit(
        &mut self,
        run: &RunId,
        pr: &PullRequest,
        repo: &str,
        title: String,
        body: String,
    ) {
        let Some((d_title, d_body)) = drafted(pr, repo) else {
            return;
        };
        let changed = title != d_title || body != d_body;
        let flow = self.entries.entry(run.clone()).or_default();
        flow.edits.retain(|e| e.repo != repo);
        if changed {
            flow.edits.push(PrDraftEdit {
                repo: repo.to_owned(),
                title,
                body,
            });
        }
        if *flow == ShipFlow::default() {
            self.entries.remove(run);
        }
    }

    /// The event that asks the host for `intent` on `run`, when `view`
    /// offers it; none otherwise, and none again until the host answers.
    pub fn request(
        &mut self,
        run: &RunId,
        intent: ShipIntent,
        view: &ReviewShip,
        pr: Option<&PullRequest>,
    ) -> Option<WorkspaceEvent> {
        if !view.actions.contains(&intent) {
            return None;
        }
        let (event, pending) = match intent {
            ShipIntent::Write => (
                WorkspaceEvent::PreparePullRequest { run: run.clone() },
                Pending::Writing,
            ),
            ShipIntent::Open => {
                let pr = pr?;
                // What the screen shows is what opens (issue #104).
                let (title, body) = self
                    .text(run, pr, &pr.repo)
                    .map(|(t, b)| (t.to_owned(), b.to_owned()))
                    .unwrap_or_default();
                let sibling_edits =
                    self.entries.get(run).map_or_else(Vec::new, |flow| {
                        flow.edits
                            .iter()
                            .filter(|e| e.repo != pr.repo)
                            .cloned()
                            .collect()
                    });
                (
                    WorkspaceEvent::CreatePullRequest {
                        run: run.clone(),
                        title,
                        body,
                        draft: pr.draft,
                        keep_pushing: pr.keep_pushing,
                        reviewers: Vec::new(),
                        sibling_edits,
                    },
                    Pending::Opening,
                )
            }
            ShipIntent::Merge => (
                WorkspaceEvent::MergePullRequest { run: run.clone() },
                Pending::Merging,
            ),
        };
        let flow = self.entries.entry(run.clone()).or_default();
        flow.pending = Some(pending);
        flow.error = None;
        if intent == ShipIntent::Write {
            // Written again, the draft is new: earlier edits are gone.
            flow.edits.clear();
        }
        Some(event)
    }

    /// Reads the host's answer, if `update` is one. A draft or a
    /// failure answers writing; an opened (or failed) set answers
    /// opening, as the set is reported while its branches go up; merging
    /// waits for the merge's own answer, as the forge's polls go on
    /// meanwhile.
    pub fn observe(&mut self, update: &HostUpdate) {
        let (run, answers, error): (&RunId, &[Pending], Option<String>) =
            match update {
                HostUpdate::PullRequest { run, pr } => {
                    let failed = match &pr.state {
                        PrState::Failed(msg) if !pr.is_open() => {
                            Some(msg.clone())
                        }
                        _ => None,
                    };
                    let answers: &[Pending] =
                        if pr.is_open() || failed.is_some() {
                            &[Pending::Writing, Pending::Opening]
                        } else {
                            &[Pending::Writing]
                        };
                    (run, answers, failed)
                }
                HostUpdate::PullRequestState { run, state } => {
                    let failed = match state {
                        PrState::Failed(msg) => Some(msg.clone()),
                        _ => None,
                    };
                    (run, &[Pending::Writing, Pending::Opening], failed)
                }
                HostUpdate::PullRequestMerged { run, .. } => (
                    run,
                    &[Pending::Writing, Pending::Opening, Pending::Merging],
                    None,
                ),
                HostUpdate::ShipFailed { run, error } => (
                    run,
                    &[Pending::Writing, Pending::Opening, Pending::Merging],
                    Some(error.clone()),
                ),
                _ => return,
            };
        let Some(flow) = self.entries.get_mut(run) else {
            if let Some(error) = error {
                self.entries.insert(
                    run.clone(),
                    ShipFlow {
                        pending: None,
                        error: Some(error),
                        edits: Vec::new(),
                    },
                );
            }
            return;
        };
        let open = match update {
            HostUpdate::PullRequest { pr, .. } => pr.is_open(),
            HostUpdate::PullRequestState { state, .. } => {
                state.is_open_or_done()
            }
            _ => false,
        };
        if open {
            // Opened, the texts are the forge's now.
            flow.edits.clear();
        }
        match flow.pending {
            Some(pending) if answers.contains(&pending) => {
                flow.pending = None;
                flow.error = error;
            }
            Some(_) => {}
            None => {
                if error.is_some() {
                    flow.error = error;
                }
            }
        }
        if *flow == ShipFlow::default() {
            self.entries.remove(run);
        }
    }
}

/// What vouches for the work.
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
pub enum ValidationKind {
    /// The tests the run passed, as its pull request says.
    #[n(0)]
    Tests,
    /// The forge's checks on the pushed branch.
    #[n(1)]
    Checks,
}

impl ValidationKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Tests => "Tests",
            Self::Checks => "Checks",
        }
    }
}

/// Whether validation still speaks for the revision it vouches for.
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
pub enum Freshness {
    /// It ran on the revision there now.
    #[n(0)]
    Current,
    /// It ran on another revision: `now` is there instead.
    #[n(1)]
    Stale {
        #[n(0)]
        now: String,
    },
    /// Either revision is not known yet.
    #[n(2)]
    Unknown,
}

impl Freshness {
    fn of(on: Option<&str>, now: Option<&str>) -> Self {
        match (on, now) {
            (Some(on), Some(now)) if on == now => Self::Current,
            (Some(_), Some(now)) => Self::Stale {
                now: now.to_owned(),
            },
            _ => Self::Unknown,
        }
    }
}

/// One piece of validation, bound to the revision it ran on.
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
pub struct Validation {
    /// The repository's name in the project.
    #[n(0)]
    pub repo: String,
    #[n(1)]
    pub kind: ValidationKind,
    #[n(2)]
    pub outcome: Checks,
    /// What it said, in words: `14 tests passed, 4 new`.
    #[n(3)]
    pub summary: Option<String>,
    /// The revision it ran on.
    #[n(4)]
    pub on: Option<String>,
    #[n(5)]
    pub freshness: Freshness,
}

impl Validation {
    /// Whether it vouches for the revision there now.
    pub fn vouches(&self) -> bool {
        self.freshness == Freshness::Current
            && matches!(self.outcome, Checks::Passed | Checks::None)
    }
}

/// A revision as the screen prints it: its first 8 hex digits.
pub fn short(revision: &str) -> &str {
    revision.get(..8).unwrap_or(revision)
}

/// Everything the Review & ship screen shows of one run.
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
pub struct ReviewShip {
    #[n(0)]
    pub stage: Stage,
    #[n(1)]
    pub validations: Vec<Validation>,
    /// What keeps the stage from its next step, in words.
    #[n(2)]
    pub blockers: Vec<String>,
    /// What the person can ask for now, the main one first.
    #[n(3)]
    pub actions: Vec<ShipIntent>,
    /// Why the last request failed.
    #[n(4)]
    pub error: Option<String>,
    /// The repositories where the run has commits its pull request does
    /// not carry.
    #[n(5)]
    pub behind: Vec<String>,
}

/// One repository's entry in a pull request set.
struct Entry<'a> {
    repo: &'a str,
    number: Option<u64>,
    draft: bool,
    tests: Option<&'a str>,
    state: &'a PrState,
    revisions: &'a Revisions,
}

fn entries(pr: &PullRequest) -> Vec<Entry<'_>> {
    fn name<'a>(name: &'a str, repo: &'a str) -> &'a str {
        if name.is_empty() { repo } else { name }
    }
    let mut all = vec![Entry {
        repo: name(&pr.repo_name, &pr.repo),
        number: pr.state.number_and_url().map(|(n, _)| n),
        draft: pr.draft,
        tests: pr.tests.as_deref(),
        state: &pr.state,
        revisions: &pr.revisions,
    }];
    all.extend(pr.siblings.iter().map(|sib| Entry {
        repo: name(&sib.repo_name, &sib.repo),
        number: sib.state.number_and_url().map(|(n, _)| n),
        draft: sib.draft,
        tests: sib.tests.as_deref(),
        state: &sib.state,
        revisions: &sib.revisions,
    }));
    all
}

/// The Review & ship screen's state for `run`, from its view (if the
/// host sent it), its pull request set (if written) and this device's
/// flow.
pub fn review_ship(
    run: Option<&RunView>,
    pr: Option<&PullRequest>,
    flow: Option<&ShipFlow>,
) -> ReviewShip {
    let live = run.is_some_and(|run| run.status.is_live());
    let heads = run.map(|run| &run.heads);
    let head = |repo: &str| heads.and_then(|heads| heads.get(repo));
    let pending = flow.and_then(|flow| flow.pending);
    let error = flow.and_then(|flow| flow.error.clone());

    let mut validations = Vec::new();
    let mut behind = Vec::new();
    let mut checks_blockers = Vec::new();
    if let Some(pr) = pr {
        for entry in entries(pr) {
            let settled = matches!(
                entry.state,
                PrState::Merged { .. } | PrState::Closed { .. }
            );
            if let Some(tests) = entry.tests.filter(|t| !t.is_empty()) {
                let on = entry.revisions.tests_on.as_deref();
                validations.push(Validation {
                    repo: entry.repo.to_owned(),
                    kind: ValidationKind::Tests,
                    outcome: Checks::Passed,
                    summary: Some(tests.to_owned()),
                    on: on.map(str::to_owned),
                    freshness: Freshness::of(
                        on,
                        head(entry.repo).map(String::as_str),
                    ),
                });
            }
            if let PrState::Opened { checks, .. } = entry.state {
                let on = entry.revisions.checks_on.as_deref();
                let pushed = entry.revisions.pushed.as_deref();
                let freshness = Freshness::of(on, pushed);
                let at = entry.number.map_or_else(
                    || entry.repo.to_owned(),
                    |n| format!("{}#{n}", entry.repo),
                );
                match (&freshness, pushed) {
                    (Freshness::Stale { now }, _) => {
                        checks_blockers.push(format!(
                            "{at}: checks ran on {}, the branch is at {}",
                            short(on.unwrap_or_default()),
                            short(now)
                        ));
                    }
                    (Freshness::Unknown, Some(pushed)) => {
                        checks_blockers.push(format!(
                            "{at}: no checks reported for {} yet",
                            short(pushed)
                        ));
                    }
                    (Freshness::Unknown, None) => {
                        checks_blockers
                            .push(format!("{at}: no checks reported yet"));
                    }
                    (Freshness::Current, _) if *checks == Checks::Running => {
                        checks_blockers.push(format!("{at}: checks running"));
                    }
                    (Freshness::Current, _) => {}
                }
                if entry.draft {
                    checks_blockers
                        .push(format!("{at}: still a draft on the forge"));
                }
                validations.push(Validation {
                    repo: entry.repo.to_owned(),
                    kind: ValidationKind::Checks,
                    outcome: *checks,
                    summary: None,
                    on: on.map(str::to_owned),
                    freshness,
                });
            }
            if !settled
                && let (Some(carried), Some(now)) =
                    (entry.revisions.revision.as_deref(), head(entry.repo))
                && carried != now
            {
                behind.push(entry.repo.to_owned());
            }
        }
    }

    let merged = run
        .is_some_and(|run| matches!(run.ending, Some(Ending::Merged { .. })))
        || pr.is_some_and(|pr| {
            pr.all_merged()
                || (pr.total_prs() == 0
                    && matches!(pr.state, PrState::Merged { .. }))
        });

    let stage = if merged {
        Stage::Merged
    } else if let Some(pending) = pending {
        match pending {
            Pending::Writing => Stage::Writing,
            Pending::Opening => Stage::Opening,
            Pending::Merging => Stage::Merging,
        }
    } else {
        match pr {
            None if live => Stage::Working,
            None if error.is_some() => Stage::Failed,
            None => Stage::Review,
            Some(pr) if !pr.is_open() => match &pr.state {
                PrState::Creating => Stage::Opening,
                PrState::Failed(_) => Stage::Failed,
                _ if !behind.is_empty() => Stage::Outdated,
                _ => Stage::Draft,
            },
            Some(pr) => {
                let merging = entries(pr)
                    .iter()
                    .any(|e| matches!(e.state, PrState::Merging { .. }));
                if merging {
                    Stage::Merging
                } else if !pr.has_live_prs() {
                    Stage::Closed
                } else if pr.ready_to_merge()
                    && !live
                    && behind.is_empty()
                    && checks_blockers.is_empty()
                    && validations
                        .iter()
                        .filter(|v| v.kind == ValidationKind::Checks)
                        .all(Validation::vouches)
                {
                    Stage::Ready
                } else {
                    Stage::InReview
                }
            }
        }
    };

    let mut blockers = Vec::new();
    if matches!(
        stage,
        Stage::Draft | Stage::Outdated | Stage::InReview | Stage::Review
    ) && live
    {
        blockers.push("The run is still working".to_owned());
    }
    if stage == Stage::Outdated {
        blockers.push(format!(
            "The run changed in {} after the draft was written",
            behind.join(", ")
        ));
    }
    if stage == Stage::InReview {
        for repo in &behind {
            blockers.push(format!(
                "{repo} has commits the pull request does not carry"
            ));
        }
        if let Some(attention) = pr.and_then(PullRequest::needs_attention) {
            blockers.push(attention);
        }
        for blocker in checks_blockers {
            if !blockers.contains(&blocker) {
                blockers.push(blocker);
            }
        }
    }

    let actions = match stage {
        Stage::Review | Stage::Failed | Stage::Outdated if !live => {
            vec![ShipIntent::Write]
        }
        Stage::Draft if !live => vec![ShipIntent::Open, ShipIntent::Write],
        Stage::Ready => vec![ShipIntent::Merge],
        _ => Vec::new(),
    };

    ReviewShip {
        stage,
        validations,
        blockers,
        actions,
        error,
        behind,
    }
}

/// Whether `run` has a Review & ship screen to offer: a top-level run
/// that is not going and did not end, or one with a pull request set.
pub fn offers_review(run: &RunView, pr: Option<&PullRequest>) -> bool {
    pr.is_some()
        || (matches!(run.origin, Origin::Root)
            && !run.status.is_live()
            && !matches!(
                run.ending,
                Some(Ending::Landed { .. } | Ending::Dropped)
            ))
}

#[cfg(test)]
mod edits;

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use heiko_agent::event::StopReason;
    use heiko_crdt::dot::ReplicaId;

    use super::*;
    use crate::{
        pull_request::Review,
        view::RunStatus,
        workspace::headless::HeadlessWorkspace,
    };

    const REPO: &str = "api";

    fn run_id() -> RunId {
        RunId("ship-run".into())
    }

    fn rev(n: u32) -> String {
        format!("{n:08x}aaaaaaaa")
    }

    fn sha(n: u32) -> String {
        format!("{n:08x}bbbbbbbb")
    }

    fn workspace(live: bool, head: u32) -> HeadlessWorkspace {
        let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([7; 16]));
        let mut view = RunView::new(run_id(), "Ship it", "coder", "model");
        view.status = status(live);
        let _ = ws.apply(&HostUpdate::Run(Box::new(view)), 0);
        heads(&mut ws, head);
        ws
    }

    fn status(live: bool) -> RunStatus {
        if live {
            RunStatus::Running
        } else {
            RunStatus::Finished(StopReason::Stop)
        }
    }

    fn set_live(ws: &mut HeadlessWorkspace, live: bool) {
        let run = run_id();
        let view = ws.synced.runs.iter_mut().find(|v| v.id == run).unwrap();
        view.status = status(live);
    }

    fn heads(ws: &mut HeadlessWorkspace, head: u32) {
        let _ = ws.apply(
            &HostUpdate::RunHeads {
                run: run_id(),
                heads: [(REPO.to_owned(), rev(head))].into(),
            },
            0,
        );
    }

    fn draft(on: u32) -> PullRequest {
        PullRequest {
            repo: "acme/api".into(),
            repo_name: REPO.into(),
            head: "heiko/ship".into(),
            base: "main".into(),
            mergeable: true,
            title: "Ship it".into(),
            tests: Some("3 tests passed".into()),
            keep_pushing: true,
            state: PrState::Draft,
            revisions: Revisions {
                revision: Some(rev(on)),
                tests_on: Some(rev(on)),
                ..Revisions::default()
            },
            ..PullRequest::default()
        }
    }

    /// The model host's opened pull request.
    #[derive(Debug, Clone)]
    struct Opened {
        revision: u32,
        tests_on: u32,
        pushed: u32,
        checks_on: Option<u32>,
        checks: Checks,
    }

    impl Opened {
        fn pr(&self) -> PullRequest {
            let mut pr = draft(self.tests_on);
            pr.state = PrState::Opened {
                number: 1,
                url: "https://github.com/acme/api/pull/1".into(),
                checks: self.checks,
                review: Review::Approved,
                mergeable: true,
            };
            pr.revisions = Revisions {
                revision: Some(rev(self.revision)),
                pushed: Some(sha(self.pushed)),
                tests_on: Some(rev(self.tests_on)),
                checks_on: self.checks_on.map(sha),
            };
            pr
        }

        /// Whether merging now merges what the run has, checked green.
        fn mergeable(&self, head: u32, live: bool) -> bool {
            !live
                && self.revision == head
                && self.checks_on == Some(self.pushed)
                && matches!(self.checks, Checks::Passed | Checks::None)
        }
    }

    // A plain test for each case the model is about.

    /// Checks reported for the first push do not vouch for a later one:
    /// the row reads stale and Merge is not offered, until the forge
    /// reports for the branch as it is.
    #[test]
    fn checks_from_an_earlier_push_are_stale_and_block_merge() {
        let mut ws = workspace(false, 2);
        let mut opened = Opened {
            revision: 2,
            tests_on: 1,
            pushed: 2,
            checks_on: Some(1),
            checks: Checks::Passed,
        };
        let _ = ws.apply(
            &HostUpdate::PullRequest {
                run: run_id(),
                pr: Box::new(opened.pr()),
            },
            0,
        );
        let view = ws.review_ship(&run_id());
        assert_eq!(view.stage, Stage::InReview);
        assert!(view.actions.is_empty());
        let checks = view
            .validations
            .iter()
            .find(|v| v.kind == ValidationKind::Checks)
            .unwrap();
        assert_eq!(checks.on.as_deref(), Some(sha(1).as_str()));
        assert_eq!(checks.freshness, Freshness::Stale { now: sha(2) });
        let tests = view
            .validations
            .iter()
            .find(|v| v.kind == ValidationKind::Tests)
            .unwrap();
        assert_eq!(tests.freshness, Freshness::Stale { now: rev(2) });
        assert!(
            view.blockers
                .iter()
                .any(|b| b.contains("checks ran on")
                    && b.contains(short(&sha(2)))),
            "{:?}",
            view.blockers
        );
        assert!(ws.ship(&run_id(), ShipIntent::Merge).is_empty());

        opened.checks_on = Some(2);
        let _ = ws.apply(
            &HostUpdate::PullRequest {
                run: run_id(),
                pr: Box::new(opened.pr()),
            },
            0,
        );
        let view = ws.review_ship(&run_id());
        assert_eq!(view.stage, Stage::Ready);
        assert_eq!(view.actions, vec![ShipIntent::Merge]);
    }

    /// A draft written before the run's last turn is out of date: it is
    /// not opened, only written again.
    #[test]
    fn a_draft_goes_out_of_date_when_the_run_commits_again() {
        let mut ws = workspace(false, 1);
        let _ = ws.apply(
            &HostUpdate::PullRequest {
                run: run_id(),
                pr: Box::new(draft(1)),
            },
            0,
        );
        assert_eq!(ws.review_ship(&run_id()).stage, Stage::Draft);
        assert_eq!(
            ws.review_ship(&run_id()).actions,
            vec![ShipIntent::Open, ShipIntent::Write]
        );

        heads(&mut ws, 2);
        let view = ws.review_ship(&run_id());
        assert_eq!(view.stage, Stage::Outdated);
        assert_eq!(view.actions, vec![ShipIntent::Write]);
        assert_eq!(view.behind, vec![REPO.to_owned()]);
        assert!(ws.ship(&run_id(), ShipIntent::Open).is_empty());
        assert_eq!(
            ws.ship(&run_id(), ShipIntent::Write),
            vec![WorkspaceEvent::PreparePullRequest { run: run_id() }]
        );
    }

    /// Merge is sent once: polls while it runs do not offer it again, and
    /// the forge's refusal comes back as the screen's error.
    #[test]
    fn merge_is_sent_once_until_the_host_answers() {
        let mut ws = workspace(false, 1);
        let opened = Opened {
            revision: 1,
            tests_on: 1,
            pushed: 1,
            checks_on: Some(1),
            checks: Checks::Passed,
        };
        let update = HostUpdate::PullRequest {
            run: run_id(),
            pr: Box::new(opened.pr()),
        };
        let _ = ws.apply(&update, 0);
        assert_eq!(
            ws.ship(&run_id(), ShipIntent::Merge),
            vec![WorkspaceEvent::MergePullRequest { run: run_id() }]
        );
        assert!(ws.ship(&run_id(), ShipIntent::Merge).is_empty());
        let _ = ws.apply(&update, 0);
        assert_eq!(ws.review_ship(&run_id()).stage, Stage::Merging);
        assert!(ws.ship(&run_id(), ShipIntent::Merge).is_empty());

        let _ = ws.apply(
            &HostUpdate::ShipFailed {
                run: run_id(),
                error: "head moved".into(),
            },
            0,
        );
        let view = ws.review_ship(&run_id());
        assert_eq!(view.stage, Stage::Ready);
        assert_eq!(view.error.as_deref(), Some("head moved"));
        let _ = ws.apply(&update, 0);
        assert_eq!(
            ws.review_ship(&run_id()).error.as_deref(),
            Some("head moved"),
            "a poll keeps the last error"
        );
        assert_eq!(ws.ship(&run_id(), ShipIntent::Merge).len(), 1);
        assert_eq!(ws.review_ship(&run_id()).error, None);
        let _ = ws.apply(
            &HostUpdate::PullRequestMerged {
                run: run_id(),
                prs: 1,
            },
            0,
        );
        assert_eq!(ws.review_ship(&run_id()).stage, Stage::Merged);
        assert_eq!(ws.ship.get(&run_id()), None);
    }

    /// Opening is answered by the opened set, not by the set reported
    /// while its branches go up.
    #[test]
    fn opening_waits_for_the_opened_set() {
        let mut ws = workspace(false, 1);
        let _ = ws.apply(
            &HostUpdate::PullRequest {
                run: run_id(),
                pr: Box::new(draft(1)),
            },
            0,
        );
        let sent = ws.ship(&run_id(), ShipIntent::Open);
        assert!(matches!(
            sent.as_slice(),
            [WorkspaceEvent::CreatePullRequest { title, .. }] if title == "Ship it"
        ));
        let _ = ws.apply(
            &HostUpdate::PullRequest {
                run: run_id(),
                pr: Box::new(draft(1)),
            },
            0,
        );
        assert_eq!(ws.review_ship(&run_id()).stage, Stage::Opening);
        let opened = Opened {
            revision: 1,
            tests_on: 1,
            pushed: 1,
            checks_on: None,
            checks: Checks::Running,
        };
        let _ = ws.apply(
            &HostUpdate::PullRequest {
                run: run_id(),
                pr: Box::new(opened.pr()),
            },
            0,
        );
        let view = ws.review_ship(&run_id());
        assert_eq!(view.stage, Stage::InReview);
        assert!(
            view.blockers
                .iter()
                .any(|b| b.contains("no checks reported")),
            "{:?}",
            view.blockers
        );
    }

    /// Only a top-level run that stopped, or one with a set, offers the
    /// screen; a working run reads Working.
    #[test]
    fn review_is_offered_for_stopped_top_level_runs() {
        let mut view = RunView::new(run_id(), "t", "a", "m");
        view.status = status(true);
        assert!(!offers_review(&view, None));
        assert_eq!(review_ship(Some(&view), None, None).stage, Stage::Working);
        view.status = status(false);
        assert!(offers_review(&view, None));
        let review = review_ship(Some(&view), None, None);
        assert_eq!(review.stage, Stage::Review);
        assert_eq!(review.actions, vec![ShipIntent::Write]);
        view.origin = Origin::Fork {
            from: RunId("parent".into()),
            turn: 1,
        };
        assert!(!offers_review(&view, None));
        assert!(offers_review(&view, Some(&draft(1))));
    }

    // The model.

    struct ShipModel {
        ws: HeadlessWorkspace,
        live: bool,
        head: u32,
        pushes: u32,
        /// The model host's draft, by the head it was written on.
        draft: Option<u32>,
        opened: Option<Opened>,
        merged: bool,
        /// What the screen sent and the host has not answered.
        sent: Vec<WorkspaceEvent>,
    }

    impl ShipModel {
        fn new() -> Self {
            Self {
                ws: workspace(false, 1),
                live: false,
                head: 1,
                pushes: 0,
                draft: None,
                opened: None,
                merged: false,
                sent: Vec::new(),
            }
        }

        fn publish(&mut self, update: HostUpdate) {
            let _ = self.ws.apply(&update, 0);
            self.check();
        }

        fn publish_set(&mut self) {
            let pr = match (&self.opened, self.draft) {
                (Some(opened), _) => opened.pr(),
                (None, Some(on)) => draft(on),
                (None, None) => return,
            };
            self.publish(HostUpdate::PullRequest {
                run: run_id(),
                pr: Box::new(pr),
            });
        }

        fn ask(&mut self, intent: ShipIntent, tc: &TestCase) {
            let before = self.ws.review_ship(&run_id());
            let sent = self.ws.ship(&run_id(), intent);
            assert_eq!(
                !sent.is_empty(),
                before.actions.contains(&intent),
                "{intent:?} is sent exactly when offered: {before:?}"
            );
            if !sent.is_empty() {
                assert!(self.sent.is_empty(), "one request at a time");
                assert!(
                    self.ws.ship(&run_id(), intent).is_empty(),
                    "never twice before an answer"
                );
            }
            let asked = !sent.is_empty();
            self.sent.extend(sent);
            self.check();
            // The host often answers before anything else happens.
            if asked && tc.draw(gs::booleans()) {
                self.answer(tc);
            }
        }

        fn answer(&mut self, tc: &TestCase) {
            let Some(event) = self.sent.pop() else {
                return;
            };
            let run = run_id();
            match event {
                WorkspaceEvent::PreparePullRequest { .. } => {
                    if tc.draw(gs::booleans()) {
                        self.draft = Some(self.head);
                        self.publish_set();
                    } else {
                        self.publish(HostUpdate::PullRequestState {
                            run,
                            state: PrState::Failed("no forge".into()),
                        });
                        if let Some(pr) =
                            self.ws.synced.pull_requests.get(&run_id())
                            && matches!(pr.state, PrState::Failed(_))
                        {
                            self.draft = None;
                        }
                    }
                }
                WorkspaceEvent::CreatePullRequest { .. } => {
                    // The host refuses a draft the run moved past.
                    if self.live || self.draft != Some(self.head) {
                        self.publish(HostUpdate::PullRequestState {
                            run,
                            state: PrState::Failed("stale draft".into()),
                        });
                        self.draft = None;
                    } else {
                        self.pushes += 1;
                        self.opened = Some(Opened {
                            revision: self.head,
                            tests_on: self.head,
                            pushed: self.pushes,
                            checks_on: None,
                            checks: Checks::Running,
                        });
                        self.publish_set();
                    }
                }
                WorkspaceEvent::MergePullRequest { .. } => {
                    let ok = self
                        .opened
                        .as_ref()
                        .is_some_and(|o| o.mergeable(self.head, self.live));
                    if ok {
                        self.merged = true;
                        self.publish(HostUpdate::PullRequestMerged {
                            run,
                            prs: 1,
                        });
                    } else {
                        self.publish(HostUpdate::ShipFailed {
                            run,
                            error: "refused".into(),
                        });
                    }
                }
                other => panic!("unexpected {other:?}"),
            }
        }

        fn check(&self) {
            let view = self.ws.review_ship(&run_id());
            if !self.sent.is_empty() {
                assert!(view.actions.is_empty(), "{view:?}");
            }
            if self.merged {
                assert_eq!(view.stage, Stage::Merged);
                assert!(view.actions.is_empty());
            }
            // Validation is current exactly while it ran on the revision
            // there now.
            for v in &view.validations {
                let now = match (v.kind, &self.opened) {
                    (ValidationKind::Tests, _) => rev(self.head),
                    (ValidationKind::Checks, Some(o)) => sha(o.pushed),
                    (ValidationKind::Checks, None) => {
                        panic!("checks without an opened set")
                    }
                };
                let want = match &v.on {
                    None => Freshness::Unknown,
                    Some(on) if *on == now => Freshness::Current,
                    Some(_) => Freshness::Stale { now },
                };
                assert_eq!(v.freshness, want, "{v:?}");
            }
            // Merge is offered only when merging merges the run's work,
            // checked green on the revision the branch is at.
            if view.actions.contains(&ShipIntent::Merge) {
                let opened = self.opened.as_ref().expect("an opened set");
                assert!(opened.mergeable(self.head, self.live), "{opened:?}");
                assert!(
                    view.validations
                        .iter()
                        .filter(|v| v.kind == ValidationKind::Checks)
                        .all(Validation::vouches)
                );
            }
            if view.actions.contains(&ShipIntent::Open) {
                assert_eq!(self.draft, Some(self.head));
                assert!(!self.live);
            }
        }
    }

    #[hegel::state_machine]
    impl ShipModel {
        #[rule(weight = 2)]
        fn turn(&mut self, tc: TestCase) {
            if self.merged {
                return;
            }
            self.live = true;
            set_live(&mut self.ws, true);
            if tc.draw(gs::booleans()) {
                self.head += 1;
                heads(&mut self.ws, self.head);
            }
            self.check();
        }

        #[rule(weight = 2)]
        fn finish(&mut self, _tc: TestCase) {
            self.live = false;
            set_live(&mut self.ws, false);
            self.check();
        }

        #[rule(weight = 3)]
        fn write(&mut self, tc: TestCase) {
            self.ask(ShipIntent::Write, &tc);
        }

        #[rule(weight = 3)]
        fn open(&mut self, tc: TestCase) {
            self.ask(ShipIntent::Open, &tc);
        }

        #[rule(weight = 3)]
        fn merge(&mut self, tc: TestCase) {
            self.ask(ShipIntent::Merge, &tc);
        }

        #[rule(weight = 4)]
        fn host_answers(&mut self, tc: TestCase) {
            self.answer(&tc);
        }

        /// Takes a stopped run through write, open and a green poll in
        /// one go, through the screen, so the later rules start from an
        /// open set often.
        #[rule(weight = 2)]
        fn ship_through(&mut self, _tc: TestCase) {
            if self.merged || self.opened.is_some() || !self.sent.is_empty() {
                return;
            }
            self.live = false;
            set_live(&mut self.ws, false);
            let run = run_id();
            for intent in [ShipIntent::Write, ShipIntent::Open] {
                let sent = self.ws.ship(&run, intent);
                assert_eq!(sent.len(), 1, "{intent:?} offered");
                match intent {
                    ShipIntent::Write => self.draft = Some(self.head),
                    _ => {
                        self.pushes += 1;
                        self.opened = Some(Opened {
                            revision: self.head,
                            tests_on: self.head,
                            pushed: self.pushes,
                            checks_on: Some(self.pushes),
                            checks: Checks::Passed,
                        });
                    }
                }
                self.publish_set();
            }
            assert_eq!(self.ws.review_ship(&run).stage, Stage::Ready);
        }

        #[rule(weight = 3)]
        fn forge_reports_checks(&mut self, tc: TestCase) {
            if self.merged {
                return;
            }
            let checks = match tc.draw(gs::integers::<u8>().max_value(3)) {
                0 => Checks::Running,
                1 => Checks::Passed,
                2 => Checks::Failed,
                _ => Checks::None,
            };
            let Some(opened) = &mut self.opened else {
                return;
            };
            opened.checks_on = Some(opened.pushed);
            opened.checks = checks;
            self.publish_set();
        }

        #[rule(weight = 2)]
        fn keep_pushing(&mut self, _tc: TestCase) {
            if self.merged {
                return;
            }
            let head = self.head;
            let Some(opened) = &mut self.opened else {
                return;
            };
            if opened.revision == head {
                return;
            }
            self.pushes += 1;
            opened.revision = head;
            opened.pushed = self.pushes;
            self.publish_set();
        }
    }

    #[hegel::test(test_cases = 400)]
    fn review_and_ship_state_machine_laws(tc: TestCase) {
        hegel::stateful::machine(ShipModel::new()).steps(60).run(tc);
    }
}

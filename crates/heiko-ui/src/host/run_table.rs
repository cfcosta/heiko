//! Normalized per-run in-memory table for [`super::Host`]: one [`RunEntry`]
//! per [`RunId`] instead of ten parallel hash maps, with a `statig` state
//! machine ([`RunShipping`]) making draft vs open vs merged pull request
//! states mutually exclusive and monotonic.

use std::collections::HashMap;

use heiko_agent::{agent::Prompt, event::RunEvent, tool::RunId};
use heiko_ui_remote::{
    models::ModelChoice,
    pull_request::PullRequest,
};
use statig::{
    Outcome::{self, Handled, Transition},
    blocking::{IntoStateMachineExt as _, StateMachine},
    state_machine,
};

use super::{
    Going,
    entering,
    idle,
    pull_request::OpenPr,
    queue,
};

/// What the host knows of one run of this session: the repository it
/// started in, those it entered since, its workspace, which has the
/// same name in each, and the model it runs on.
#[derive(Debug, Clone, Default)]
pub(super) struct SessionRun {
    pub(super) repo: Option<String>,
    /// The other repositories it works in, by name, in the order it
    /// entered them.
    pub(super) others: Vec<String>,
    pub(super) workspace: Option<String>,
    pub(super) choice: Option<ModelChoice>,
    /// The id of the issue it works on (ADR 0075), once known.
    pub(super) issue: Option<String>,
}

/// Inputs to [`RunShipping`].
pub(super) enum ShippingInput {
    /// Save or replace a PR draft while not yet open/merged.
    SaveDraft(Box<PullRequest>),
    /// Open (or re-open) the pull request set on the forge.
    Open(Vec<OpenPr>),
    /// Update open pull request state (checks/review/head SHA) while open.
    UpdateOpen(Vec<OpenPr>),
    /// Restore an open pull request set from SQLite on startup.
    RestoreOpen(Vec<OpenPr>),
    /// Mark the open pull request set as merged (terminal unless cleared).
    MarkMerged(usize),
    /// Reset back to `Unshipped` (e.g., when closing/clearing).
    Clear,
}

#[derive(Default)]
struct Shipping;

#[state_machine(initial = "State::unshipped()")]
impl Shipping {
    #[state]
    fn unshipped(event: &ShippingInput) -> Outcome<State> {
        match event {
            ShippingInput::SaveDraft(draft) => {
                Transition(State::drafting(draft.clone()))
            }
            ShippingInput::Open(prs) | ShippingInput::RestoreOpen(prs) => {
                Transition(State::open(prs.clone()))
            }
            ShippingInput::UpdateOpen(_)
            | ShippingInput::MarkMerged(_)
            | ShippingInput::Clear => Handled,
        }
    }

    #[state]
    fn drafting(
        draft: &mut Box<PullRequest>,
        event: &ShippingInput,
    ) -> Outcome<State> {
        match event {
            ShippingInput::SaveDraft(next) => {
                *draft = next.clone();
                Handled
            }
            ShippingInput::Open(prs) | ShippingInput::RestoreOpen(prs) => {
                Transition(State::open(prs.clone()))
            }
            ShippingInput::Clear => Transition(State::unshipped()),
            ShippingInput::UpdateOpen(_) | ShippingInput::MarkMerged(_) => {
                Handled
            }
        }
    }

    #[state]
    fn open(prs: &mut Vec<OpenPr>, event: &ShippingInput) -> Outcome<State> {
        match event {
            ShippingInput::Open(next) | ShippingInput::UpdateOpen(next) => {
                *prs = next.clone();
                Handled
            }
            ShippingInput::MarkMerged(count) => {
                Transition(State::merged(*count))
            }
            ShippingInput::Clear => Transition(State::unshipped()),
            // An already-open PR set is never overwritten by a draft or
            // stale startup restore.
            ShippingInput::SaveDraft(_) | ShippingInput::RestoreOpen(_) => {
                Handled
            }
        }
    }

    #[state]
    fn merged(_prs: &usize, event: &ShippingInput) -> Outcome<State> {
        match event {
            ShippingInput::Clear => Transition(State::unshipped()),
            // Once merged, ignore draft/open/update/restore transitions.
            ShippingInput::SaveDraft(_)
            | ShippingInput::Open(_)
            | ShippingInput::UpdateOpen(_)
            | ShippingInput::RestoreOpen(_)
            | ShippingInput::MarkMerged(_) => Handled,
        }
    }
}

/// Per-run pull request shipping state machine: `Unshipped` → `Drafting`
/// → `Open` → `Merged`.
pub(super) struct RunShipping(StateMachine<Shipping>);

impl Default for RunShipping {
    fn default() -> Self {
        Self(Shipping.state_machine())
    }
}

impl RunShipping {
    pub(super) fn save_draft(&mut self, draft: PullRequest) {
        self.0.handle(&ShippingInput::SaveDraft(Box::new(draft)));
    }

    pub(super) fn open(&mut self, prs: Vec<OpenPr>) {
        self.0.handle(&ShippingInput::Open(prs));
    }

    pub(super) fn update_open(&mut self, prs: Vec<OpenPr>) {
        self.0.handle(&ShippingInput::UpdateOpen(prs));
    }

    pub(super) fn restore_open(&mut self, prs: Vec<OpenPr>) {
        self.0.handle(&ShippingInput::RestoreOpen(prs));
    }

    pub(super) fn mark_merged(&mut self, count: usize) {
        self.0.handle(&ShippingInput::MarkMerged(count));
    }

    #[allow(dead_code)]
    pub(super) fn clear(&mut self) {
        self.0.handle(&ShippingInput::Clear);
    }

    pub(super) fn draft(&self) -> Option<&PullRequest> {
        match self.0.state() {
            State::Drafting { draft } => Some(draft.as_ref()),
            _ => None,
        }
    }

    pub(super) fn open_prs(&self) -> Option<&[OpenPr]> {
        match self.0.state() {
            State::Open { prs } => Some(prs.as_slice()),
            _ => None,
        }
    }

    #[cfg(test)]
    fn merged_count(&self) -> Option<usize> {
        match self.0.state() {
            State::Merged { _prs } => Some(*_prs),
            _ => None,
        }
    }
}

/// All in-memory host state belonging to a single run.
#[derive(Default)]
pub(super) struct RunEntry {
    pub(super) session: SessionRun,
    pub(super) working: Option<entering::Working>,
    /// Live turn control + `statig` `Live -> Ending` state machine.
    pub(super) going: Option<Going>,
    /// Pull request shipping `statig` state machine.
    pub(super) shipping: RunShipping,
    /// Steering messages queued for this run that it has not read yet.
    pub(super) unread: Vec<Prompt>,
    /// Events buffered before the interface has received this run's view.
    pub(super) unshown: Option<Vec<RunEvent>>,
    /// Main chat's landing queue (ADR 0024).
    pub(super) lane: Option<queue::Lane>,
    /// Latest landing preview per parent `RunId`.
    pub(super) previews: HashMap<RunId, queue::Preview>,
    /// Idle-compaction tracking after the run's last turn.
    pub(super) idle: Option<idle::Idle>,
}

/// Normalized per-run table: one [`RunEntry`] per [`RunId`].
#[derive(Default)]
pub(super) struct RunTable {
    entries: HashMap<RunId, RunEntry>,
}

impl RunTable {
    pub(super) fn get(&self, run: &RunId) -> Option<&RunEntry> {
        self.entries.get(run)
    }

    pub(super) fn get_mut(&mut self, run: &RunId) -> Option<&mut RunEntry> {
        self.entries.get_mut(run)
    }

    pub(super) fn entry(&mut self, run: &RunId) -> &mut RunEntry {
        self.entries.entry(run.clone()).or_default()
    }

    /// Clears all non-live UI/session/shipping state for `run`, keeping any
    /// still-running `going` handle intact so `cancel`, `settle`, and
    /// `is_running` continue to track the active turn until it ends.
    /// Removes the row completely when no turn is live.
    pub(super) fn close_ui(&mut self, run: &RunId) {
        let Some(entry) = self.entries.get_mut(run) else {
            return;
        };
        if entry.going.is_none() {
            self.entries.remove(run);
            return;
        }
        entry.session = SessionRun::default();
        entry.working = None;
        entry.shipping = RunShipping::default();
        entry.unread.clear();
        entry.unshown = None;
        entry.lane = None;
        entry.previews.clear();
        entry.idle = None;
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (&RunId, &RunEntry)> {
        self.entries.iter()
    }

    pub(super) fn iter_mut(
        &mut self,
    ) -> impl Iterator<Item = (&RunId, &mut RunEntry)> {
        self.entries.iter_mut()
    }

    pub(super) fn unshown_len(&self) -> usize {
        self.entries
            .values()
            .filter(|entry| entry.unshown.is_some())
            .count()
    }

    pub(super) fn idle_len(&self) -> usize {
        self.entries
            .values()
            .filter(|entry| entry.idle.is_some())
            .count()
    }

    pub(super) fn preview_count(&self) -> usize {
        self.entries.values().map(|entry| entry.previews.len()).sum()
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    fn sample_draft(title: &str) -> PullRequest {
        PullRequest {
            repo: "acme/api".into(),
            head: "heiko/feat".into(),
            base: "main".into(),
            title: title.into(),
            ..PullRequest::default()
        }
    }

    fn sample_open(number: u64) -> Vec<OpenPr> {
        vec![OpenPr {
            repo_name: "api".into(),
            forge_repo: "acme/api".into(),
            branch: "heiko/feat".into(),
            base: "main".into(),
            title: format!("PR #{number}"),
            body: String::new(),
            summary: String::new(),
            tests: None,
            commits: Vec::new(),
            draft: false,
            keep_pushing: true,
            number,
            url: format!("https://github.com/acme/api/pull/{number}"),
            head: format!("sha-{number}"),
            change: format!("chg-{number}"),
            state: heiko_ui_remote::pull_request::PrState::Opened {
                number,
                url: format!("https://github.com/acme/api/pull/{number}"),
                checks: heiko_ui_remote::pull_request::Checks::None,
                review: heiko_ui_remote::pull_request::Review::None,
                mergeable: true,
            },
        }]
    }

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Phase {
        Unshipped,
        Drafting,
        Open,
        Merged,
    }

    struct ShippingModel {
        machine: RunShipping,
        phase: Phase,
        last_open_num: Option<u64>,
        merged_prs: Option<usize>,
    }

    impl ShippingModel {
        fn new() -> Self {
            Self {
                machine: RunShipping::default(),
                phase: Phase::Unshipped,
                last_open_num: None,
                merged_prs: None,
            }
        }

        fn check(&self) {
            // Draft, Open, and Merged are strictly mutually exclusive.
            let has_draft = self.machine.draft().is_some();
            let has_open = self.machine.open_prs().is_some();
            let has_merged = self.machine.merged_count().is_some();
            assert!(
                usize::from(has_draft)
                    + usize::from(has_open)
                    + usize::from(has_merged)
                    <= 1,
                "shipping states must be mutually exclusive"
            );
            match self.phase {
                Phase::Unshipped => {
                    assert!(!has_draft && !has_open && !has_merged);
                }
                Phase::Drafting => {
                    assert!(has_draft && !has_open && !has_merged);
                }
                Phase::Open => {
                    assert!(!has_draft && has_open && !has_merged);
                    assert_eq!(
                        self.machine.open_prs().unwrap()[0].number,
                        self.last_open_num.unwrap()
                    );
                }
                Phase::Merged => {
                    assert!(!has_draft && !has_open && has_merged);
                    assert_eq!(self.machine.merged_count(), self.merged_prs);
                }
            }
        }
    }

    #[hegel::state_machine]
    impl ShippingModel {
        #[rule(weight = 3)]
        fn save_draft(&mut self, tc: TestCase) {
            let n = tc.draw(gs::integers::<u8>().max_value(10));
            self.machine.save_draft(sample_draft(&format!("Draft {n}")));
            if matches!(self.phase, Phase::Unshipped | Phase::Drafting) {
                self.phase = Phase::Drafting;
            }
            self.check();
        }

        #[rule(weight = 3)]
        fn open(&mut self, tc: TestCase) {
            let num = tc.draw(gs::integers::<u64>().min_value(1).max_value(50));
            self.machine.open(sample_open(num));
            if self.phase != Phase::Merged {
                self.phase = Phase::Open;
                self.last_open_num = Some(num);
            }
            self.check();
        }

        #[rule(weight = 3)]
        fn update_open(&mut self, tc: TestCase) {
            let num = tc.draw(gs::integers::<u64>().min_value(1).max_value(50));
            self.machine.update_open(sample_open(num));
            if self.phase == Phase::Open {
                self.last_open_num = Some(num);
            }
            self.check();
        }

        #[rule(weight = 2)]
        fn restore_open(&mut self, tc: TestCase) {
            let num = tc.draw(gs::integers::<u64>().min_value(1).max_value(50));
            self.machine.restore_open(sample_open(num));
            if matches!(self.phase, Phase::Unshipped | Phase::Drafting) {
                self.phase = Phase::Open;
                self.last_open_num = Some(num);
            }
            self.check();
        }

        #[rule(weight = 2)]
        fn mark_merged(&mut self, tc: TestCase) {
            let count =
                tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
            self.machine.mark_merged(count);
            if self.phase == Phase::Open {
                self.phase = Phase::Merged;
                self.merged_prs = Some(count);
            }
            self.check();
        }

        #[rule(weight = 1)]
        fn clear(&mut self, _tc: TestCase) {
            self.machine.clear();
            self.phase = Phase::Unshipped;
            self.last_open_num = None;
            self.merged_prs = None;
            self.check();
        }
    }

    #[hegel::test(test_cases = 200)]
    fn run_shipping_state_machine_laws(tc: TestCase) {
        hegel::stateful::machine(ShippingModel::new())
            .steps(25)
            .run(tc);
    }

    #[test]
    fn close_ui_removes_idle_row_and_clears_shipping() {
        let mut table = RunTable::default();
        let idle_run = RunId("idle".into());
        table.entry(&idle_run).session.repo = Some("api".into());
        table.entry(&idle_run).shipping.save_draft(sample_draft("d"));
        table.close_ui(&idle_run);
        assert!(table.get(&idle_run).is_none());
    }
}

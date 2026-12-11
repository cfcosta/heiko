//! Normalized per-run in-memory table for [`super::Host`]: one [`RunEntry`]
//! per [`RunId`] instead of ten parallel hash maps, with a `statig` state
//! machine ([`RunShipping`]) making draft vs open vs merged pull request
//! states mutually exclusive and monotonic.

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use heiko_agent::{agent::Prompt, event::RunEvent, tool::RunId};
use heiko_ui_state::{
    models::ModelChoice,
    pull_request::{LocalBookmark, PullRequest},
};
use statig::{
    Outcome::{self, Handled, Transition},
    blocking::{IntoStateMachineExt as _, StateMachine},
    state_machine,
};

use super::{
    Turn,
    idle,
    pull_request::{OpenPr, RepoShipProgress},
    queue,
};

/// Snapshot of `(repo_name -> run_head commit_id)` taken when a PR draft is
/// prepared, used to reject stale drafts before shipping (issue #37).
pub(super) type DraftSnapshot = BTreeMap<String, Option<String>>;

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
    /// Save or replace a PR draft while not yet shipping/open/merged.
    SaveDraft {
        draft: Box<PullRequest>,
        snapshot: DraftSnapshot,
    },
    /// Persist partial per-repo shipping progress while a multi-repo ship is
    /// in flight or interrupted (issue #1).
    SaveProgress {
        draft: Box<PullRequest>,
        snapshot: DraftSnapshot,
        progress: Vec<RepoShipProgress>,
        local_bookmarks: Vec<LocalBookmark>,
    },
    /// Restore partial shipping progress from SQLite on startup (issue #1).
    RestoreProgress {
        draft: Box<PullRequest>,
        progress: Vec<RepoShipProgress>,
        local_bookmarks: Vec<LocalBookmark>,
    },
    /// Open (or re-open) the pull request set on the forge.
    Open(Vec<OpenPr>),
    /// Update open pull request state (checks/review/head SHA/partial merge)
    /// while open.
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
            ShippingInput::SaveDraft { draft, snapshot } => {
                Transition(State::drafting(draft.clone(), snapshot.clone()))
            }
            ShippingInput::SaveProgress {
                draft,
                snapshot,
                progress,
                local_bookmarks,
            } => Transition(State::shipping(
                draft.clone(),
                snapshot.clone(),
                progress.clone(),
                local_bookmarks.clone(),
            )),
            ShippingInput::RestoreProgress {
                draft,
                progress,
                local_bookmarks,
            } => Transition(State::shipping(
                draft.clone(),
                DraftSnapshot::new(),
                progress.clone(),
                local_bookmarks.clone(),
            )),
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
        snapshot: &mut DraftSnapshot,
        event: &ShippingInput,
    ) -> Outcome<State> {
        match event {
            ShippingInput::SaveDraft {
                draft: next,
                snapshot: next_snap,
            } => {
                *draft = next.clone();
                *snapshot = next_snap.clone();
                Handled
            }
            ShippingInput::SaveProgress {
                draft: next,
                snapshot: next_snap,
                progress,
                local_bookmarks,
            } => Transition(State::shipping(
                next.clone(),
                next_snap.clone(),
                progress.clone(),
                local_bookmarks.clone(),
            )),
            ShippingInput::RestoreProgress {
                draft: next,
                progress,
                local_bookmarks,
            } => Transition(State::shipping(
                next.clone(),
                DraftSnapshot::new(),
                progress.clone(),
                local_bookmarks.clone(),
            )),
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
    fn shipping(
        draft: &mut Box<PullRequest>,
        snapshot: &mut DraftSnapshot,
        progress: &mut Vec<RepoShipProgress>,
        local_bookmarks: &mut Vec<LocalBookmark>,
        event: &ShippingInput,
    ) -> Outcome<State> {
        match event {
            ShippingInput::SaveProgress {
                draft: next,
                snapshot: next_snap,
                progress: next_progress,
                local_bookmarks: next_local,
            } => {
                *draft = next.clone();
                *snapshot = next_snap.clone();
                *progress = next_progress.clone();
                *local_bookmarks = next_local.clone();
                Handled
            }
            ShippingInput::Open(prs) => Transition(State::open(prs.clone())),
            ShippingInput::Clear => Transition(State::unshipped()),
            // An in-flight partial ship must resume or be cleared, never
            // overwritten by a fresh draft or stale startup restore.
            ShippingInput::SaveDraft { .. }
            | ShippingInput::RestoreProgress { .. }
            | ShippingInput::UpdateOpen(_)
            | ShippingInput::RestoreOpen(_)
            | ShippingInput::MarkMerged(_) => Handled,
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
            // If all prior PRs are already merged (e.g., externally merged
            // while unshipped local work kept the run non-finalized, #4),
            // allow preparing a follow-up PR draft.
            ShippingInput::SaveDraft { draft, snapshot }
                if !prs.iter().any(|p| p.state.is_live()) =>
            {
                Transition(State::drafting(draft.clone(), snapshot.clone()))
            }
            // An already-open PR set is never overwritten by a draft or
            // stale startup restore.
            ShippingInput::SaveDraft { .. }
            | ShippingInput::SaveProgress { .. }
            | ShippingInput::RestoreProgress { .. }
            | ShippingInput::RestoreOpen(_) => Handled,
        }
    }

    #[state]
    fn merged(_prs: &usize, event: &ShippingInput) -> Outcome<State> {
        match event {
            ShippingInput::Clear => Transition(State::unshipped()),
            // Once merged, ignore draft/shipping/open/update/restore.
            ShippingInput::SaveDraft { .. }
            | ShippingInput::SaveProgress { .. }
            | ShippingInput::RestoreProgress { .. }
            | ShippingInput::Open(_)
            | ShippingInput::UpdateOpen(_)
            | ShippingInput::RestoreOpen(_)
            | ShippingInput::MarkMerged(_) => Handled,
        }
    }
}

/// Per-run pull request shipping state machine: `Unshipped` → `Drafting`
/// → `Shipping` (resumable partial progress) → `Open` → `Merged`.
pub(super) struct RunShipping(StateMachine<Shipping>);

impl Default for RunShipping {
    fn default() -> Self {
        Self(Shipping.state_machine())
    }
}

impl RunShipping {
    pub(super) fn save_draft(
        &mut self,
        draft: PullRequest,
        snapshot: DraftSnapshot,
    ) {
        self.0.handle(&ShippingInput::SaveDraft {
            draft: Box::new(draft),
            snapshot,
        });
    }

    pub(super) fn save_progress(
        &mut self,
        draft: PullRequest,
        snapshot: DraftSnapshot,
        progress: Vec<RepoShipProgress>,
        local_bookmarks: Vec<LocalBookmark>,
    ) {
        self.0.handle(&ShippingInput::SaveProgress {
            draft: Box::new(draft),
            snapshot,
            progress,
            local_bookmarks,
        });
    }

    pub(super) fn restore_progress(
        &mut self,
        draft: PullRequest,
        progress: Vec<RepoShipProgress>,
        local_bookmarks: Vec<LocalBookmark>,
    ) {
        self.0.handle(&ShippingInput::RestoreProgress {
            draft: Box::new(draft),
            progress,
            local_bookmarks,
        });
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
            State::Drafting { draft, .. } | State::Shipping { draft, .. } => {
                Some(draft.as_ref())
            }
            _ => None,
        }
    }

    pub(super) fn draft_snapshot(&self) -> Option<&DraftSnapshot> {
        match self.0.state() {
            State::Drafting { snapshot, .. }
            | State::Shipping { snapshot, .. }
                if !snapshot.is_empty() =>
            {
                Some(snapshot)
            }
            _ => None,
        }
    }

    pub(super) fn shipping_progress(
        &self,
    ) -> Option<(&[RepoShipProgress], &[LocalBookmark])> {
        match self.0.state() {
            State::Shipping {
                progress,
                local_bookmarks,
                ..
            } => Some((progress.as_slice(), local_bookmarks.as_slice())),
            _ => None,
        }
    }

    pub(super) fn open_prs(&self) -> Option<&[OpenPr]> {
        match self.0.state() {
            State::Open { prs } => Some(prs.as_slice()),
            _ => None,
        }
    }

    pub(super) fn is_merged(&self) -> bool {
        matches!(self.0.state(), State::Merged { .. })
    }

    #[cfg(test)]
    fn merged_count(&self) -> Option<usize> {
        match self.0.state() {
            State::Merged { _prs } => Some(*_prs),
            _ => None,
        }
    }
}

mod follow_up {
    use std::collections::VecDeque;

    use heiko_agent::agent::Prompt;
    use heiko_ui_state::models::ModelChoice;
    use statig::{
        Outcome::{self, Handled, Transition},
        blocking::{IntoStateMachineExt as _, StateMachine},
        state_machine,
    };

    /// Inputs to [`RunFollowUp`].
    enum FollowUpInput {
        BeginOrQueue {
            is_running: bool,
            item: (Prompt, ModelChoice),
        },
        FinishStarting,
        TakeNext,
        Clear,
    }

    #[derive(Default)]
    struct FollowUp {
        /// Whether the most recent `BeginOrQueue` should proceed immediately.
        proceed: bool,
        /// Item popped by the most recent `TakeNext`.
        taken: Option<(Prompt, ModelChoice)>,
    }

    #[state_machine(initial = "State::idle()")]
    impl FollowUp {
        #[state]
        fn idle(&mut self, event: &FollowUpInput) -> Outcome<State> {
            self.proceed = false;
            self.taken = None;
            match event {
                FollowUpInput::BeginOrQueue { is_running, .. } => {
                    self.proceed = true;
                    if *is_running {
                        Handled
                    } else {
                        Transition(State::starting(VecDeque::new()))
                    }
                }
                FollowUpInput::FinishStarting
                | FollowUpInput::TakeNext
                | FollowUpInput::Clear => Handled,
            }
        }

        #[state]
        fn starting(
            &mut self,
            queue: &mut VecDeque<(Prompt, ModelChoice)>,
            event: &FollowUpInput,
        ) -> Outcome<State> {
            self.proceed = false;
            self.taken = None;
            match event {
                FollowUpInput::BeginOrQueue { item, .. } => {
                    queue.push_back(item.clone());
                    Handled
                }
                FollowUpInput::FinishStarting => {
                    if queue.is_empty() {
                        Transition(State::idle())
                    } else {
                        let carried = std::mem::take(queue);
                        Transition(State::queued(carried))
                    }
                }
                FollowUpInput::TakeNext => {
                    self.taken = queue.pop_front();
                    if self.taken.is_some() {
                        Handled
                    } else {
                        Transition(State::idle())
                    }
                }
                FollowUpInput::Clear => Transition(State::idle()),
            }
        }

        #[state]
        fn queued(
            &mut self,
            queue: &mut VecDeque<(Prompt, ModelChoice)>,
            event: &FollowUpInput,
        ) -> Outcome<State> {
            self.proceed = false;
            self.taken = None;
            match event {
                FollowUpInput::BeginOrQueue { item, .. } => {
                    queue.push_back(item.clone());
                    Handled
                }
                FollowUpInput::TakeNext => {
                    self.taken = queue.pop_front();
                    if self.taken.is_some() {
                        let carried = std::mem::take(queue);
                        Transition(State::starting(carried))
                    } else {
                        Transition(State::idle())
                    }
                }
                FollowUpInput::Clear => Transition(State::idle()),
                FollowUpInput::FinishStarting => Handled,
            }
        }
    }

    /// Per-run sequential follow-up state machine for `Say` bursts on idle
    /// chats: `Idle` ↔ `Starting { queue }` ↔ `Queued { queue }`.
    pub(in super::super) struct RunFollowUp(StateMachine<FollowUp>);

    impl Default for RunFollowUp {
        fn default() -> Self {
            Self(FollowUp::default().state_machine())
        }
    }

    impl RunFollowUp {
        pub(in super::super) fn begin_or_queue(
            &mut self,
            is_running: bool,
            prompt: Prompt,
            model: ModelChoice,
        ) -> bool {
            self.0.handle(&FollowUpInput::BeginOrQueue {
                is_running,
                item: (prompt, model),
            });
            self.0.proceed
        }

        pub(in super::super) fn finish_starting(&mut self) {
            self.0.handle(&FollowUpInput::FinishStarting);
        }

        pub(in super::super) fn take_next(
            &mut self,
        ) -> Option<(Prompt, ModelChoice)> {
            self.0.handle(&FollowUpInput::TakeNext);
            self.0.taken.clone()
        }

        pub(in super::super) fn clear(&mut self) {
            self.0.handle(&FollowUpInput::Clear);
        }

        #[cfg(test)]
        pub(super) fn is_starting(&self) -> bool {
            matches!(self.0.state(), State::Starting { .. })
        }

        #[cfg(test)]
        pub(super) fn queued_len(&self) -> usize {
            match self.0.state() {
                State::Starting { queue } | State::Queued { queue } => {
                    queue.len()
                }
                State::Idle {} => 0,
            }
        }
    }
}

pub(super) use self::follow_up::RunFollowUp;

/// An update for a newly started run buffered until the interface has
/// received its [`heiko_ui_state::view::RunView`].
#[derive(Debug, Clone)]
pub enum Unshown {
    Event(RunEvent),
    PluginRecord {
        run: RunId,
        plugin: String,
        body: serde_json::Value,
    },
}

/// All in-memory host state belonging to a single run.
#[derive(Default)]
pub(super) struct RunEntry {
    pub(super) session: SessionRun,
    /// The turn going on, with its `statig` `Live -> Ending` machine,
    /// or the resume about to start one.
    pub(super) turn: Turn,
    /// Pull request shipping `statig` state machine.
    pub(super) shipping: RunShipping,
    /// Per-run async lock serializing ship, push, merge, and status-refresh
    /// writes (issue #50).
    pub(super) shipping_lock: Arc<tokio::sync::Mutex<()>>,
    /// Monotonic counter incremented on every ship, push, or merge mutation;
    /// `refresh_pull_requests` compares against this epoch after awaiting the
    /// forge so stale polls cannot overwrite a newer push cursor or reopen a
    /// merged run (issue #50).
    pub(super) shipping_epoch: u64,
    /// Whether a lifecycle-scoped PR watcher task is currently active for
    /// this run (issue #17).
    pub(super) pr_watching: bool,
    /// Wakes an active PR watcher immediately after a push or state change.
    pub(super) pr_watch_wake: Arc<tokio::sync::Notify>,
    /// Sequential follow-up `statig` state machine for `Say` bursts.
    pub(super) follow_up: RunFollowUp,
    /// Steering messages queued for this run that it has not read yet.
    pub(super) unread: Vec<Prompt>,
    /// Updates buffered before the interface has received this run's view.
    pub(super) unshown: Option<Vec<Unshown>>,
    /// Main chat's landing queue (ADR 0024).
    pub(super) lane: Option<queue::Lane>,
    /// Latest landing preview per parent `RunId`.
    pub(super) previews: HashMap<RunId, queue::Preview>,
    /// Idle-compaction tracking after the run's last turn.
    pub(super) idle: Option<idle::Idle>,
}

impl RunEntry {
    /// Increments and returns the per-run shipping epoch.
    pub(super) fn bump_shipping_epoch(&mut self) -> u64 {
        self.shipping_epoch = self.shipping_epoch.saturating_add(1);
        self.shipping_epoch
    }

    /// Applies a refreshed open-PR list only if `shipping_epoch == expected`
    /// and the run is still in `Open` (not `Merged`). Returns `true` if
    /// applied, `false` if discarded as stale (issue #50).
    pub(super) fn try_apply_refresh(
        &mut self,
        expected_epoch: u64,
        prs: Vec<OpenPr>,
    ) -> bool {
        if self.shipping_epoch != expected_epoch
            || self.shipping.is_merged()
            || self.shipping.open_prs().is_none()
        {
            return false;
        }
        self.shipping.update_open(prs);
        true
    }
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
    /// `is_running` continue to track the active turn until it ends, and
    /// an idle compaction under way, so a message after the chat opens
    /// again still stops it and waits for it. Removes the row completely
    /// when neither goes on.
    pub(super) fn close_ui(&mut self, run: &RunId) {
        let Some(entry) = self.entries.get_mut(run) else {
            return;
        };
        let compacting =
            entry.idle.as_ref().is_some_and(idle::Idle::is_compacting);
        if entry.turn.is_free() && !compacting {
            self.entries.remove(run);
            return;
        }
        entry.session = SessionRun::default();
        entry.shipping = RunShipping::default();
        entry.follow_up.clear();
        entry.unread.clear();
        entry.unshown = None;
        entry.lane = None;
        entry.previews.clear();
        if !compacting {
            entry.idle = None;
        }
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
        self.entries
            .values()
            .map(|entry| entry.previews.len())
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use hegel::{TestCase, generators as gs};

    use super::*;

    fn idle_request() -> heiko_ai::responses::request::Settings {
        heiko_ai::responses::request::Settings {
            speed: Default::default(),
            model: "gpt".into(),
            instructions: None,
            tools: Vec::new(),
            reasoning: None,
            text_format: None,
            max_output_tokens: None,
            lineage: None,
        }
    }

    /// One chat's idle compaction against the chat being closed and
    /// opened again around it: a message always stops the compaction
    /// under way and waits for it, however often the chat was closed.
    struct ClosedCompaction {
        table: RunTable,
        run: RunId,
        /// The model: the compaction under way, by its stop token.
        compacting: Option<tokio_util::sync::CancellationToken>,
    }

    #[hegel::state_machine]
    impl ClosedCompaction {
        /// A turn ends: the chat may be compacted while idle.
        #[rule(weight = 2)]
        fn a_turn_ends(&mut self, _tc: TestCase) {
            self.table
                .entry(&self.run)
                .idle
                .get_or_insert_with(idle::Idle::default)
                .record_request(idle_request());
        }

        #[rule(weight = 2)]
        fn compaction_starts(&mut self, _tc: TestCase) {
            let cancel = tokio_util::sync::CancellationToken::new();
            let started = self
                .table
                .get_mut(&self.run)
                .and_then(|entry| entry.idle.as_mut())
                .and_then(|idle| {
                    idle.try_start_compacting(
                        None,
                        cancel.clone(),
                        tokio_util::sync::CancellationToken::new(),
                    )
                });
            if started.is_some() {
                assert!(self.compacting.is_none(), "one at a time");
                self.compacting = Some(cancel);
            }
        }

        #[rule(weight = 2)]
        fn the_chat_is_closed(&mut self, _tc: TestCase) {
            self.table.close_ui(&self.run);
        }

        #[rule]
        fn compaction_finishes(&mut self, _tc: TestCase) {
            if self.compacting.take().is_some() {
                let idle = self
                    .table
                    .get_mut(&self.run)
                    .and_then(|entry| entry.idle.as_mut())
                    .expect("a compaction keeps its chat's row");
                idle.finish_compacting();
            }
        }

        /// A message for the chat stops the compaction under way, as
        /// `Host::stop_compacting` does.
        #[rule(weight = 2)]
        fn a_message_comes(&mut self, _tc: TestCase) {
            let stopped = self
                .table
                .entry(&self.run)
                .idle
                .get_or_insert_with(idle::Idle::default)
                .stop_compacting()
                .map(|(cancel, _)| cancel);
            match (&self.compacting, stopped) {
                (Some(under_way), Some(stopped)) => {
                    stopped.cancel();
                    assert!(under_way.is_cancelled(), "another compaction");
                }
                (None, None) => {}
                (under_way, stopped) => panic!(
                    "under way {}, stopped {}",
                    under_way.is_some(),
                    stopped.is_some()
                ),
            }
        }
    }

    #[hegel::test(test_cases = 200)]
    fn a_closed_chat_keeps_its_compaction_for_the_next_message(tc: TestCase) {
        hegel::stateful::machine(ClosedCompaction {
            table: RunTable::default(),
            run: RunId("chat".into()),
            compacting: None,
        })
        .steps(25)
        .run(tc);
    }

    /// The case found: closing a chat while it compacted dropped the
    /// compaction without stopping it, and the next message did not
    /// wait for it.
    #[test]
    fn a_message_after_closing_stops_the_compaction() {
        let mut table = RunTable::default();
        let run = RunId("chat".into());
        let idle = table
            .entry(&run)
            .idle
            .get_or_insert_with(idle::Idle::default);
        idle.record_request(idle_request());
        let cancel = tokio_util::sync::CancellationToken::new();
        assert!(
            idle.try_start_compacting(
                None,
                cancel.clone(),
                tokio_util::sync::CancellationToken::new(),
            )
            .is_some()
        );
        table.close_ui(&run);
        let (stop, _) = table
            .entry(&run)
            .idle
            .get_or_insert_with(idle::Idle::default)
            .stop_compacting()
            .expect("the compaction is still there to stop");
        stop.cancel();
        assert!(cancel.is_cancelled());
    }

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
            published_commits: vec![format!("src-{number}")],
            push_error: None,
            tests_on: None,
            checks_on: None,
            state: heiko_ui_state::pull_request::PrState::Opened {
                number,
                url: format!("https://github.com/acme/api/pull/{number}"),
                checks: heiko_ui_state::pull_request::Checks::None,
                review: heiko_ui_state::pull_request::Review::None,
                mergeable: true,
            },
        }]
    }

    fn sample_progress(
        pushed: bool,
    ) -> Vec<super::super::pull_request::RepoShipProgress> {
        vec![super::super::pull_request::RepoShipProgress {
            repo_name: "api".into(),
            forge_repo: "acme/api".into(),
            branch: "heiko/feat".into(),
            base: "main".into(),
            title: "PR".into(),
            body: String::new(),
            summary: String::new(),
            tests: None,
            commits: Vec::new(),
            draft: false,
            keep_pushing: true,
            tests_on: None,
            state: if pushed {
                super::super::shipping_coordinator::RepoShipState::Pushed {
                    head: "sha-pushed".into(),
                    change: "chg-1".into(),
                    published_commits: vec!["src-1".into()],
                }
            } else {
                super::super::shipping_coordinator::RepoShipState::Pending
            },
        }]
    }

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Phase {
        Unshipped,
        Drafting,
        Shipping,
        Open,
        Merged,
    }

    struct ShippingModel {
        entry: RunEntry,
        phase: Phase,
        last_open_num: Option<u64>,
        last_snapshot: Option<DraftSnapshot>,
        merged_prs: Option<usize>,
        in_flight_poll: Option<(u64, u64)>,
    }

    impl ShippingModel {
        fn new() -> Self {
            Self {
                entry: RunEntry::default(),
                phase: Phase::Unshipped,
                last_open_num: None,
                last_snapshot: None,
                merged_prs: None,
                in_flight_poll: None,
            }
        }

        fn check(&self) {
            let has_draft_only = self.entry.shipping.draft().is_some()
                && self.entry.shipping.shipping_progress().is_none();
            let has_shipping =
                self.entry.shipping.shipping_progress().is_some();
            let has_open = self.entry.shipping.open_prs().is_some();
            let has_merged = self.entry.shipping.merged_count().is_some();
            assert!(
                usize::from(has_draft_only)
                    + usize::from(has_shipping)
                    + usize::from(has_open)
                    + usize::from(has_merged)
                    <= 1,
                "shipping states must be mutually exclusive"
            );
            match self.phase {
                Phase::Unshipped => {
                    assert!(
                        !has_draft_only
                            && !has_shipping
                            && !has_open
                            && !has_merged
                    );
                }
                Phase::Drafting => {
                    assert!(
                        has_draft_only
                            && !has_shipping
                            && !has_open
                            && !has_merged
                    );
                    assert_eq!(
                        self.entry.shipping.draft_snapshot(),
                        self.last_snapshot.as_ref()
                    );
                }
                Phase::Shipping => {
                    assert!(
                        !has_draft_only
                            && has_shipping
                            && !has_open
                            && !has_merged
                    );
                    assert!(self.entry.shipping.draft().is_some());
                }
                Phase::Open => {
                    assert!(
                        !has_draft_only
                            && !has_shipping
                            && has_open
                            && !has_merged
                    );
                    assert_eq!(
                        self.entry.shipping.open_prs().unwrap()[0].number,
                        self.last_open_num.unwrap()
                    );
                }
                Phase::Merged => {
                    assert!(
                        !has_draft_only
                            && !has_shipping
                            && !has_open
                            && has_merged
                    );
                    assert_eq!(
                        self.entry.shipping.merged_count(),
                        self.merged_prs
                    );
                }
            }
        }
    }

    #[hegel::state_machine]
    impl ShippingModel {
        #[rule(weight = 3)]
        fn save_draft(&mut self, tc: TestCase) {
            let n = tc.draw(gs::integers::<u8>().max_value(10));
            let mut snap = DraftSnapshot::new();
            snap.insert("api".into(), Some(format!("head-{n}")));
            self.entry
                .shipping
                .save_draft(sample_draft(&format!("Draft {n}")), snap.clone());
            if matches!(self.phase, Phase::Unshipped | Phase::Drafting) {
                self.phase = Phase::Drafting;
                self.last_snapshot = Some(snap);
            }
            self.check();
        }

        #[rule(weight = 3)]
        fn save_progress(&mut self, tc: TestCase) {
            let pushed = tc.draw(gs::booleans());
            let snap = self.last_snapshot.clone().unwrap_or_default();
            self.entry.shipping.save_progress(
                sample_draft("Shipping"),
                snap,
                sample_progress(pushed),
                Vec::new(),
            );
            if matches!(
                self.phase,
                Phase::Unshipped | Phase::Drafting | Phase::Shipping
            ) {
                self.phase = Phase::Shipping;
                self.entry.bump_shipping_epoch();
            }
            self.check();
        }

        #[rule(weight = 2)]
        fn restore_progress_after_restart(&mut self, tc: TestCase) {
            let pushed = tc.draw(gs::booleans());
            self.entry.shipping.restore_progress(
                sample_draft("Restored"),
                sample_progress(pushed),
                Vec::new(),
            );
            if matches!(self.phase, Phase::Unshipped | Phase::Drafting) {
                self.phase = Phase::Shipping;
                self.last_snapshot = None;
            }
            self.check();
        }

        #[rule(weight = 3)]
        fn open(&mut self, tc: TestCase) {
            let num = tc.draw(gs::integers::<u64>().min_value(1).max_value(50));
            self.entry.shipping.open(sample_open(num));
            if self.phase != Phase::Merged {
                self.phase = Phase::Open;
                self.last_open_num = Some(num);
                self.entry.bump_shipping_epoch();
            }
            self.check();
        }

        #[rule(weight = 3)]
        fn push_or_partial_merge(&mut self, tc: TestCase) {
            let num = tc.draw(gs::integers::<u64>().min_value(1).max_value(50));
            let partial_merged = tc.draw(gs::booleans());
            let mut prs = sample_open(num);
            if partial_merged {
                prs.push(sample_open(num + 100).pop().unwrap());
                prs[0].state = heiko_ui_state::pull_request::PrState::Merged {
                    number: num,
                    url: format!("https://github.com/acme/api/pull/{num}"),
                };
            }
            self.entry.shipping.update_open(prs);
            if self.phase == Phase::Open {
                self.last_open_num = Some(num);
                self.entry.bump_shipping_epoch();
            }
            self.check();
        }

        #[rule(weight = 3)]
        fn start_status_poll(&mut self, tc: TestCase) {
            if self.phase == Phase::Open {
                let stale_num =
                    tc.draw(gs::integers::<u64>().min_value(1).max_value(50));
                self.in_flight_poll =
                    Some((self.entry.shipping_epoch, stale_num));
            }
        }

        #[rule(weight = 3)]
        fn finish_status_poll(&mut self, _tc: TestCase) {
            let Some((poll_epoch, poll_num)) = self.in_flight_poll.take()
            else {
                return;
            };
            let applied = self
                .entry
                .try_apply_refresh(poll_epoch, sample_open(poll_num));
            if applied {
                assert_eq!(self.phase, Phase::Open);
                assert_eq!(poll_epoch, self.entry.shipping_epoch);
                self.last_open_num = Some(poll_num);
            } else {
                assert!(
                    self.phase != Phase::Open
                        || poll_epoch != self.entry.shipping_epoch,
                    "stale or post-merge poll must be rejected"
                );
            }
            self.check();
        }

        #[rule(weight = 2)]
        fn restore_open(&mut self, tc: TestCase) {
            let num = tc.draw(gs::integers::<u64>().min_value(1).max_value(50));
            self.entry.shipping.restore_open(sample_open(num));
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
            self.entry.shipping.mark_merged(count);
            if self.phase == Phase::Open {
                self.phase = Phase::Merged;
                self.merged_prs = Some(count);
                self.entry.bump_shipping_epoch();
            }
            self.check();
        }

        #[rule(weight = 1)]
        fn clear(&mut self, _tc: TestCase) {
            self.entry.shipping.clear();
            self.phase = Phase::Unshipped;
            self.last_open_num = None;
            self.last_snapshot = None;
            self.merged_prs = None;
            self.in_flight_poll = None;
            self.entry.bump_shipping_epoch();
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
        table
            .entry(&idle_run)
            .shipping
            .save_draft(sample_draft("d"), DraftSnapshot::new());
        table.close_ui(&idle_run);
        assert!(table.get(&idle_run).is_none());
    }

    struct FollowUpModel {
        machine: RunFollowUp,
        starting: bool,
        queue: VecDeque<String>,
    }

    impl FollowUpModel {
        fn new() -> Self {
            Self {
                machine: RunFollowUp::default(),
                starting: false,
                queue: VecDeque::new(),
            }
        }

        fn check(&self) {
            assert_eq!(self.machine.is_starting(), self.starting);
            assert_eq!(self.machine.queued_len(), self.queue.len());
        }
    }

    #[hegel::state_machine]
    impl FollowUpModel {
        #[rule(weight = 4)]
        fn begin_or_queue(&mut self, tc: TestCase) {
            let is_running = tc.draw(gs::booleans());
            let n = tc.draw(gs::integers::<u8>().max_value(20));
            let text = format!("say-{n}");
            let proceeded = self.machine.begin_or_queue(
                is_running,
                Prompt::from(text.clone()),
                ModelChoice::default(),
            );
            if self.starting || !self.queue.is_empty() {
                assert!(!proceeded);
                self.queue.push_back(text);
            } else {
                assert!(proceeded);
                if !is_running {
                    self.starting = true;
                }
            }
            self.check();
        }

        #[rule(weight = 3)]
        fn finish_starting(&mut self, _tc: TestCase) {
            self.machine.finish_starting();
            self.starting = false;
            self.check();
        }

        #[rule(weight = 3)]
        fn take_next(&mut self, _tc: TestCase) {
            let got = self.machine.take_next().map(|(p, _)| p.text);
            let expected = self.queue.pop_front();
            assert_eq!(got, expected);
            self.starting = expected.is_some();
            self.check();
        }

        #[rule(weight = 1)]
        fn clear(&mut self, _tc: TestCase) {
            self.machine.clear();
            self.starting = false;
            self.queue.clear();
            self.check();
        }
    }

    #[hegel::test(test_cases = 200)]
    fn run_follow_up_state_machine_laws(tc: TestCase) {
        hegel::stateful::machine(FollowUpModel::new())
            .steps(25)
            .run(tc);
    }

    #[test]
    fn follow_up_burst_and_clear_edge_cases() {
        let mut fu = RunFollowUp::default();
        // First say on idle run proceeds and marks Starting.
        assert!(fu.begin_or_queue(
            false,
            Prompt::from("one"),
            ModelChoice::default()
        ));
        // Burst messages while Starting queue in FIFO order.
        assert!(!fu.begin_or_queue(
            false,
            Prompt::from("two"),
            ModelChoice::default()
        ));
        assert!(!fu.begin_or_queue(
            true,
            Prompt::from("three"),
            ModelChoice::default()
        ));
        fu.finish_starting();
        assert!(!fu.is_starting());
        assert_eq!(fu.queued_len(), 2);

        // Taking next pops "two" and re-enters Starting.
        assert_eq!(fu.take_next().unwrap().0.text, "two");
        assert!(fu.is_starting());
        assert_eq!(fu.queued_len(), 1);

        // Clearing drops both Starting and remaining queued items.
        fu.clear();
        assert!(!fu.is_starting());
        assert_eq!(fu.queued_len(), 0);
        assert!(fu.take_next().is_none());
    }
}

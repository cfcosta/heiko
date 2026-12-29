//! Live state of a session. Publication snapshots are immutable between writes.
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};

use heiko_agent::{event::RunEvent, tool::RunId};
use heiko_ui_state::models::ModelChoice;

use super::{Turn, idle, publication::Publication};

/// Installed when a turn has stored its input. Releasing the workspace
/// also releases the session. An idle session can reopen from its origin.
pub(super) struct LocalSession {
    pub(super) checkout: Option<heiko_ui_plugin::RepoId>,
    pub(super) workspace: std::path::PathBuf,
    pub(super) choice: ModelChoice,
}

/// While an idle chat is starting, additional submissions must follow
/// in order. After admission an empty queue can accept live steering.
#[derive(Default)]
pub(super) enum RunFollowUp<T> {
    #[default]
    Direct,
    Serial(VecDeque<T>),
}

impl<T> RunFollowUp<T> {
    pub(super) fn is_direct(&self) -> bool {
        matches!(self, Self::Direct)
    }
    pub(super) fn begin_or_queue(&mut self, item: T) -> Option<T> {
        match self {
            Self::Direct => {
                *self = Self::Serial(VecDeque::new());
                Some(item)
            }
            Self::Serial(queue) => {
                queue.push_back(item);
                None
            }
        }
    }

    pub(super) fn finish_starting(&mut self) {
        if matches!(self,Self::Serial(q) if q.is_empty()) {
            *self = Self::Direct;
        }
    }

    pub(super) fn take_next(&mut self) -> Option<T> {
        let Self::Serial(queue) = self else {
            return None;
        };
        let next = queue.pop_front();
        if next.is_none() {
            *self = Self::Direct;
        }
        next
    }

    /// Earlier inputs that missed the turn keep priority over later arrivals.
    pub(super) fn prepend(&mut self, items: impl Iterator<Item = T>) {
        let mut first: VecDeque<_> = items.collect();
        if !first.is_empty() {
            first.append(&mut self.clear());
            *self = Self::Serial(first);
        }
    }

    pub(super) fn clear(&mut self) -> VecDeque<T> {
        match std::mem::take(self) {
            Self::Direct => VecDeque::new(),
            Self::Serial(pending) => pending,
        }
    }
}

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
    pub(super) session: Option<LocalSession>,
    /// The active turn,
    /// or the resume about to start one.
    pub(super) turn: Turn,
    /// Identity also guards against out-of-order poll results.
    pub(super) publication: Option<Arc<Publication>>,
    /// Per-run async lock serializing ship, push, merge, and status-refresh
    /// writes (issue #50).
    pub(super) shipping_lock: Arc<tokio::sync::Mutex<()>>,
    /// Whether a lifecycle-scoped PR watcher task is currently active for
    /// this run (issue #17).
    pub(super) pr_watching: bool,
    /// Wakes an active PR watcher immediately after a push or state change.
    pub(super) pr_watch_wake: Arc<tokio::sync::Notify>,
    /// Background results are persisted in arrival order even while the model is busy.
    pub(super) completions: RunFollowUp<heiko_ui_plugin::Wake>,
    /// Messages waiting for a preceding turn.
    pub(super) follow_up: RunFollowUp<super::driver::Say>,
    /// Updates buffered before the interface has received this run's view.
    pub(super) unshown: Option<Vec<Unshown>>,
    /// Idle-compaction tracking after the run's last turn.
    pub(super) idle: Option<idle::Idle>,
}

/// Normalized per-run table: one [`RunEntry`] per [`RunId`].
#[derive(Default)]
pub(super) struct RunTable {
    entries: HashMap<RunId, RunEntry>,
    openings: HashMap<
        (super::OwnerId, super::IssueId),
        std::sync::Weak<tokio::sync::Mutex<()>>,
    >,
}

impl RunTable {
    /// The UI, paired clients and an Inbox compete for the same local issue.
    /// Unrelated issues proceed independently. No lock lives past the start.
    pub(super) fn admission(
        &mut self,
        owner: super::OwnerId,
        issue: &super::IssueId,
    ) -> Arc<tokio::sync::Mutex<()>> {
        self.openings.retain(|_, lock| lock.strong_count() != 0);
        let slot = self.openings.entry((owner, issue.clone())).or_default();
        if let Some(gate) = slot.upgrade() {
            return gate;
        }
        let gate = Arc::default();
        *slot = Arc::downgrade(&gate);
        gate
    }

    pub(super) fn opening(
        &self,
        owner: super::OwnerId,
        issue: &super::IssueId,
    ) -> bool {
        self.openings
            .get(&(owner, issue.clone()))
            .is_some_and(|gate| gate.strong_count() > 0)
    }

    pub(super) fn get(&self, run: &RunId) -> Option<&RunEntry> {
        self.entries.get(run)
    }

    pub(super) fn get_mut(&mut self, run: &RunId) -> Option<&mut RunEntry> {
        self.entries.get_mut(run)
    }

    pub(super) fn entry(&mut self, run: &RunId) -> &mut RunEntry {
        self.entries.entry(run.clone()).or_default()
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (&RunId, &RunEntry)> {
        self.entries.iter()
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
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use hegel::{TestCase, generators as gs};

    use super::*;

    struct FollowUpModel {
        machine: RunFollowUp<String>,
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
            match &self.machine {
                RunFollowUp::Direct => {
                    assert!(!self.starting && self.queue.is_empty())
                }
                RunFollowUp::Serial(q) => {
                    assert!(self.starting || !self.queue.is_empty());
                    assert_eq!(q, &self.queue);
                }
            }
        }
    }

    #[hegel::state_machine]
    impl FollowUpModel {
        #[rule(weight = 4)]
        fn begin_or_queue(&mut self, tc: TestCase) {
            let n = tc.draw(gs::integers::<u8>().max_value(20));
            let text = format!("say-{n}");
            let proceeded = self.machine.begin_or_queue(text.clone());
            if self.starting || !self.queue.is_empty() {
                assert!(proceeded.is_none());
                self.queue.push_back(text);
            } else {
                assert_eq!(proceeded.as_ref(), Some(&text));
                self.starting = true;
            }
            self.check();
        }

        #[rule(weight = 3)]
        fn finish_starting(&mut self, _tc: TestCase) {
            self.machine.finish_starting();
            self.starting = false;
            self.check();
        }

        #[rule(weight = 2)]
        fn retry_unread(&mut self, tc: TestCase) {
            let words = tc.draw(gs::vecs(gs::text().max_size(5)).max_size(4));
            self.machine.prepend(words.iter().cloned());
            for word in words.into_iter().rev() {
                self.queue.push_front(word);
            }
            self.check();
        }

        #[rule(weight = 3)]
        fn take_next(&mut self, _tc: TestCase) {
            let got = self.machine.take_next();
            let expected = self.queue.pop_front();
            assert_eq!(got, expected);
            self.starting = expected.is_some();
            self.check();
        }

        #[rule(weight = 1)]
        fn clear(&mut self, _tc: TestCase) {
            assert_eq!(self.machine.clear(), self.queue);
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
}

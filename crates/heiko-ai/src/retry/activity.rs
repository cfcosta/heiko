//! Exactly one built-in transport owns each reserved attempt until it
//! finishes or is dropped. Keep counters local to avoid locking per byte
//! or token. Only milestones and the terminal snapshot cross the mutex.

use tokio::time::Instant;

use super::{Attempt, AttemptBudget, AttemptOutcome, InFlight, TransportKind};
use crate::event::AssistantEvent;

/// Local milestones only advance. A new attempt starts with a new owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Progress {
    Waiting,
    Accepted,
    Output,
    Finished,
}

#[derive(Debug)]
pub(crate) struct Activity {
    pub(crate) budget: AttemptBudget,
    pub(crate) number: u32,
    started: Instant,
    bytes: usize,
    progress: Progress,
    work: Option<InFlight>,
}

impl Activity {
    pub(crate) fn claim(
        budget: AttemptBudget,
        kind: TransportKind,
        quota: &super::Quota,
    ) -> Result<Self, &'static str> {
        let number = budget.claim(kind, quota)?;
        Ok(Self::new(budget, number))
    }

    pub(super) fn new(budget: AttemptBudget, number: u32) -> Self {
        Self {
            work: Some(budget.in_flight()),
            budget,
            number,
            started: Instant::now(),
            bytes: 0,
            progress: Progress::Waiting,
        }
    }

    /// A recoverable refusal ended one attempt. Start the clock for
    /// its replacement only when the budget authorized the resend.
    pub(crate) fn recover(&mut self) -> bool {
        let Some(next) = self.budget.recover(self.number) else {
            return false;
        };
        *self = next;
        true
    }

    /// The tail takes ownership before a terminal event releases the
    /// activity. Dropping either owner wakes waiters exactly once.
    pub(crate) fn handoff(&mut self) -> InFlight {
        self.work.take().expect("a single tail per attempt")
    }

    pub(crate) fn dispatch(&self) {
        if self.progress != Progress::Waiting {
            return;
        }
        self.budget.current(|record| {
            record.queued_for = self.started.elapsed();
            record.dispatch();
        });
    }

    pub(crate) fn received(&mut self, len: usize) {
        self.bytes = self.bytes.saturating_add(len);
    }

    /// Report the first acknowledgement even when it has no response id.
    pub(crate) fn acknowledge(&mut self) -> bool {
        if self.progress != Progress::Waiting {
            return false;
        }
        self.progress = Progress::Accepted;
        self.budget.current(|record| {
            record.accepted_after = Some(self.started.elapsed());
            record.accept();
        });
        true
    }

    pub(crate) fn observe(&mut self, event: &AssistantEvent) -> bool {
        if self.progress == Progress::Finished || !is_output(event) {
            return false;
        }
        if self.progress != Progress::Output {
            self.acknowledge();
            self.progress = Progress::Output;
            self.budget.current(|record| {
                record.first_output_after = Some(self.started.elapsed());
            });
        }
        true
    }

    pub(crate) fn finish(&mut self, outcome: AttemptOutcome) {
        self.finish_with(|_| outcome);
    }

    pub(crate) fn finish_with(
        &mut self,
        update: impl FnOnce(&mut Attempt) -> AttemptOutcome,
    ) {
        if std::mem::replace(&mut self.progress, Progress::Finished)
            == Progress::Finished
        {
            return;
        }
        self.budget.current(|record| {
            record.elapsed = Some(self.started.elapsed());
            record.response_bytes = self.bytes;
            let outcome = update(record);
            record.settle(outcome);
        });
    }
}

impl Drop for Activity {
    fn drop(&mut self) {
        self.finish(AttemptOutcome::Cancelled);
    }
}

fn is_output(event: &AssistantEvent) -> bool {
    match event {
        AssistantEvent::TextDelta { delta, .. }
        | AssistantEvent::ThinkingDelta { delta, .. }
        | AssistantEvent::ToolCallDelta { delta, .. } => !delta.is_empty(),
        AssistantEvent::ToolCallStart { .. }
        | AssistantEvent::ToolCallEnd { .. } => true,
        AssistantEvent::TextEnd { content, .. } => !content.text.is_empty(),
        AssistantEvent::ThinkingEnd { content, .. } => {
            !content.thinking.is_empty()
        }
        _ => false,
    }
}

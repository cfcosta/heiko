//! Exactly one built-in transport owns each reserved attempt until it
//! finishes or is dropped. Keep counters local to avoid locking per byte
//! or token. Only milestones and the terminal snapshot cross the mutex.

use tokio::time::Instant;

use super::{
    Attempt,
    AttemptBudget,
    AttemptReason,
    Class,
    Delivery,
    InFlight,
    TransportKind,
};
use crate::event::AssistantEvent;

pub(crate) const IN_USE: &str = "inference attempt budget already used";

#[derive(Debug)]
pub(crate) struct Activity {
    pub(crate) budget: AttemptBudget,
    pub(crate) number: u32,
    started: Instant,
    bytes: usize,
    accepted: bool,
    output: bool,
    finished: bool,
    work: Option<InFlight>,
}

impl Activity {
    pub(crate) fn claim(
        budget: AttemptBudget,
        kind: TransportKind,
    ) -> Option<Self> {
        let number = budget.claim(kind)?;
        Some(Self::new(budget, number))
    }

    pub(super) fn new(budget: AttemptBudget, number: u32) -> Self {
        Self {
            work: Some(budget.in_flight()),
            budget,
            number,
            started: Instant::now(),
            bytes: 0,
            accepted: false,
            output: false,
            finished: false,
        }
    }

    /// A recoverable refusal ended one attempt. Start the clock for
    /// its replacement only when the budget authorized the resend.
    pub(crate) fn recover(&mut self, reason: AttemptReason) -> bool {
        if !self.finished || !self.budget.recover(reason) {
            return false;
        }
        *self = Self::new(self.budget.clone(), self.number + 1);
        true
    }

    /// The tail takes ownership before a terminal event releases the
    /// activity. Dropping either owner wakes waiters exactly once.
    pub(crate) fn handoff(&mut self) -> InFlight {
        self.work.take().expect("a single tail per attempt")
    }

    pub(crate) fn dispatch(&self) {
        self.budget.current(|record| {
            record.queued_for = self.started.elapsed();
            record.delivery = Delivery::Dispatched;
        });
    }

    pub(crate) fn received(&mut self, len: usize) {
        self.bytes = self.bytes.saturating_add(len);
    }

    /// Report the first acknowledgement even when it has no response id.
    pub(crate) fn acknowledge(&mut self) -> bool {
        if self.accepted {
            return false;
        }
        self.accepted = true;
        self.budget.current(|record| {
            record.accepted_after = Some(self.started.elapsed());
            record.delivery = Delivery::Accepted;
        });
        true
    }

    pub(crate) fn observe(&mut self, event: &AssistantEvent) -> bool {
        let progress = is_output(event);
        if !self.output && progress {
            self.acknowledge();
            self.output = true;
            self.budget.current(|record| {
                record.first_output_after = Some(self.started.elapsed());
            });
        }
        progress
    }

    pub(crate) fn finish<T>(
        &mut self,
        update: impl FnOnce(&mut Attempt) -> T,
    ) -> T {
        self.finished = true;
        self.budget.current(|record| {
            record.elapsed = Some(self.started.elapsed());
            record.response_bytes = self.bytes;
            update(record)
        })
    }
}

impl Drop for Activity {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        self.finish(|record| {
            record.cancelled = true;
            record.class = Some(Class::Fatal);
            record.delivery = match record.delivery {
                Delivery::Preparing => {
                    if record.transport == Some(TransportKind::WebSocket) {
                        record.queued_for = record.elapsed.unwrap_or_default();
                    }
                    Delivery::Rejected
                }
                Delivery::Dispatched => Delivery::Ambiguous,
                phase => phase,
            };
        });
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

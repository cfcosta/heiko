//! One logical input across transport recoveries and delayed retries.
//! The driver supplies events and wakeups. The call owns the answer,
//! retry budget and charges outside the final answer. It never polls a stream.
//!
//! Begin with [`Input::Ready`]. On [`Effect::Send`], call the session with
//! [`InferenceCall::budget`]. Feed events from that stream one at a time.
//! On [`Effect::Retry`], drop the stream before waiting. A retry is already
//! reserved. Feed [`Input::Ready`] again when the absolute wake time arrives.
//! Supply only events from the current stream and signal cancellation or
//! deadline expiry even when a read or wait is pending. Once the call emits
//! [`Effect::Finish`], use [`InferenceCall::into_parts`] to account for it.

use std::time::Duration;

use tokio::time::Instant;

use crate::{
    event::{Accumulator, AssistantEvent, Delta, GrammarError, Update},
    message::{AssistantMessage, Usage},
    refusal::is_context_overflow,
    retry::{AttemptBudget, Class, jitter},
};

/// Begin with `Ready`. Send it again only when the requested delay has elapsed.
pub enum Input {
    Ready,
    Event(AssistantEvent),
    Closed,
    Cancel,
    Deadline,
    /// An intentional interruption that may retain finished blocks.
    Cut,
}

/// Exactly one finish. An error reported by the provider is a response too.
#[derive(Debug, PartialEq)]
pub enum End {
    Response,
    /// Only an input rewrite can proceed. No automatic retry is pending.
    ContextOverflow,
    Cancelled,
    Deadline,
    Cut,
    /// A malformed terminal's charge is already in the total returned by
    /// [`InferenceCall::into_parts`]. Observers can report this attempt alone.
    Invalid {
        error: GrammarError,
        reported: Option<Box<Usage>>,
    },
    MissingTerminal,
}

#[derive(Debug)]
#[must_use]
pub enum Effect<'a> {
    /// Dispatch once using the call's budget.
    Send,
    Read,
    Emit(Delta<'a>),
    /// Drop the previous stream and release any permit before waiting.
    Retry {
        attempt: u32,
        delay: Duration,
        at: Instant,
        previous: &'a AssistantMessage,
    },
    Finish(End),
    /// A late event or a wakeup for a different phase.
    Ignore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Ready,
    Reading,
    Waiting(Instant),
    Finished,
}

/// The same call can drive a streaming agent or a collecting side request.
/// Configure observation and a deadline on the budget before construction.
#[derive(Debug)]
pub struct InferenceCall {
    budget: AttemptBudget,
    state: State,
    answer: Accumulator,
    spent: Usage,
}

impl InferenceCall {
    pub fn new(budget: AttemptBudget) -> Self {
        Self {
            budget,
            state: State::Ready,
            answer: Accumulator::new(),
            spent: Usage::default(),
        }
    }

    pub fn budget(&self) -> &AttemptBudget {
        &self.budget
    }

    /// The final (possibly partial) answer and all charges outside it.
    /// These include earlier attempts and any rejected terminal. A valid
    /// terminal keeps its own usage in the answer, including on error.
    pub fn into_parts(mut self) -> (Accumulator, Usage) {
        self.retire_previous();
        (self.answer, self.spent)
    }

    // During backoff the caller can still borrow the previous answer.
    // Move its charge exactly once, even if the wait is interrupted.
    fn retire_previous(&mut self) {
        if let State::Waiting(_) = self.state {
            self.spent += &self.answer.partial().expect("terminal").usage;
            self.answer = Accumulator::new();
        }
    }

    /// Advance once. The clock and jitter are sampled only on decisions,
    /// outside the hot path of an unbounded stream.
    #[inline]
    pub fn advance(&mut self, input: Input) -> Effect<'_> {
        self.step(input, Instant::now, jitter)
    }

    /// Use an explicit clock reading and a full-jitter sample in `[0, 1)`.
    /// This drives the same decisions as [`Self::advance`] during trace replay.
    /// Supply nondecreasing times and a fresh budget for each replay. Send
    /// [`Input::Deadline`] when a deadline interrupts a read or a wait.
    ///
    /// ```
    /// use std::time::Duration;
    /// use heiko_ai::{
    ///     call::{Effect, End, InferenceCall, Input},
    ///     event::{AssistantEvent, ErrorReason},
    ///     retry::{AttemptBudget, Class, RetryPolicy},
    /// };
    /// use tokio::time::Instant;
    ///
    /// let policy = RetryPolicy {
    ///     max_attempts: 2,
    ///     base: Duration::from_secs(2),
    ///     max_delay: Duration::from_secs(8),
    /// };
    /// let mut call = InferenceCall::new(AttemptBudget::new(policy));
    /// let now = Instant::now();
    /// assert!(matches!(call.advance_at(Input::Ready, now, 0.5), Effect::Send));
    /// let start = AssistantEvent::Start {
    ///     model: "test".into(), response_id: None, timestamp: 0,
    /// };
    /// assert!(matches!(call.advance(Input::Event(start)), Effect::Read));
    /// let refused = AssistantEvent::Error {
    ///     reason: ErrorReason::Error, message: "busy".into(),
    ///     class: Class::Retryable, usage: Default::default(),
    /// };
    /// let Effect::Retry { at, .. } = call.advance_at(Input::Event(refused), now, 0.5)
    ///     else { panic!("expected a retry") };
    /// assert_eq!(at, now + Duration::from_secs(1));
    /// assert!(matches!(call.advance_at(Input::Ready, now, 0.5), Effect::Ignore));
    /// assert!(matches!(call.advance(Input::Cancel), Effect::Finish(End::Cancelled)));
    /// assert!(matches!(call.advance_at(Input::Ready, at, 0.5), Effect::Ignore));
    /// ```
    pub fn advance_at(
        &mut self,
        input: Input,
        now: Instant,
        jitter: f64,
    ) -> Effect<'_> {
        self.step(input, || now, || jitter)
    }

    #[inline]
    fn step(
        &mut self,
        input: Input,
        clock: impl Fn() -> Instant,
        sample: impl FnOnce() -> f64,
    ) -> Effect<'_> {
        use State::*;
        let end = match input {
            _ if self.state == Finished => return Effect::Ignore,
            Input::Ready if self.state == Reading => return Effect::Ignore,
            Input::Ready => {
                if matches!(self.state, Waiting(at) if clock() < at) {
                    return Effect::Ignore;
                }
                if self.budget.deadline().is_some_and(|at| clock() >= at) {
                    End::Deadline
                } else {
                    self.retire_previous();
                    self.state = Reading;
                    return Effect::Send;
                }
            }
            Input::Cancel => End::Cancelled,
            Input::Deadline => End::Deadline,
            _ if self.state != Reading => return Effect::Ignore,
            Input::Cut => End::Cut,
            Input::Closed => End::MissingTerminal,
            Input::Event(event) => return self.receive(event, clock, sample),
        };
        self.retire_previous();
        self.state = Finished;
        Effect::Finish(end)
    }

    #[inline]
    fn receive(
        &mut self,
        event: AssistantEvent,
        clock: impl Fn() -> Instant,
        sample: impl FnOnce() -> f64,
    ) -> Effect<'_> {
        let update = self.answer.apply(event, |error, event| {
            let reported = event.terminal_usage().map(|usage| {
                self.spent += usage;
                Box::new(usage.clone())
            });
            End::Invalid { error, reported }
        });
        let end = match update {
            Err(invalid) => invalid,
            Ok(Update::Boundary) => return Effect::Read,
            Ok(Update::Fragment(delta)) => return Effect::Emit(delta),
            Ok(Update::Failure(message, class))
                if message.content.is_empty() =>
            {
                let now = clock();
                if let Some((attempt, delay)) =
                    self.budget.retry_at(class, sample(), now)
                {
                    let at = now + delay;
                    self.state = State::Waiting(at);
                    return Effect::Retry {
                        attempt,
                        delay,
                        at,
                        previous: message,
                    };
                }
                if (class == Class::ContextOverflow
                    || message
                        .error_message
                        .as_deref()
                        .is_some_and(is_context_overflow))
                    && self.budget.can_repair_at(now)
                {
                    End::ContextOverflow
                } else {
                    End::Response
                }
            }
            // Even a misclassified custom error after output cannot replay.
            Ok(Update::Terminal | Update::Failure(..)) => End::Response,
        };
        self.state = State::Finished;
        Effect::Finish(end)
    }
}

#[cfg(test)]
mod tests;

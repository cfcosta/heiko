//! One budget per logical inference input. A protocol recovery consumes
//! the same capacity as a delayed retry in the runner.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use super::{Class, RetryPolicy};
use crate::refusal::Refusal;

/// The route used for a particular attempt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransportKind {
    WebSocket,
    Http,
}

/// What the client knows about delivery. A closed socket after a write
/// gives no evidence that the provider rejected the request.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Delivery {
    /// Includes third-party adapters that delegate retry safety to Class.
    #[default]
    Preparing,
    /// The provider may already have received the request.
    Dispatched,
    /// A refusal or a failure known to precede dispatch.
    Rejected,
    /// The provider acknowledged the request or sent content.
    Accepted,
    /// A validated success.
    Completed,
    /// Delivery cannot be established.
    Ambiguous,
}

/// Why another attempt was allowed.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AttemptReason {
    #[default]
    Initial,
    Backoff,
    FullResend,
    Reconnect,
    /// The server explicitly refused the WebSocket handshake.
    HttpFallback,
    /// An earlier fallback succeeded on the same account and credential.
    HttpCooldown,
}

/// Metadata for one reserved attempt. These records deliberately omit
/// authorization, transcripts, response bodies and error message text.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Attempt {
    pub reason: AttemptReason,
    pub transport: Option<TransportKind>,
    pub delivery: Delivery,
    pub status: Option<u16>,
    pub http_version: Option<http::Version>,
    /// The account-local credential generation of an explicitly
    /// unsupported upgrade. Never present for a model or OAuth error.
    pub upgrade_generation: Option<u64>,
    pub request_id: Option<String>,
    pub code: Option<String>,
    pub retry_after: Option<Duration>,
    /// Time queued before this transport dispatched the request.
    pub queued_for: Duration,
    pub class: Option<Class>,
}

impl Attempt {
    pub(crate) fn refusal(&mut self, refusal: &Refusal) {
        self.status = refusal.status.or(self.status);
        if let Some(id) = &refusal.request_id {
            self.request_id = Some(id.clone());
        }
        self.code = refusal.code.clone();
        self.class = Some(refusal.class());
    }

    fn may_repeat(&self) -> bool {
        matches!(self.delivery, Delivery::Preparing | Delivery::Rejected)
    }
}

/// Give each independent request its own budget. Pass clones to the
/// transport and retain the original to inspect the whole attempt history.
/// The first attempt counts even when retries are disabled.
#[derive(Clone, Debug)]
pub struct AttemptBudget {
    policy: RetryPolicy,
    observed: bool,
    attempts: Arc<Mutex<Vec<Attempt>>>,
}

impl Default for AttemptBudget {
    fn default() -> Self {
        Self::new(RetryPolicy::default())
    }
}

impl AttemptBudget {
    pub fn new(policy: RetryPolicy) -> Self {
        Self {
            policy,
            observed: false,
            attempts: Arc::new(Mutex::new(vec![Attempt::default()])),
        }
    }

    /// An observer admits every attempt individually. A transport must
    /// return to that observer before it can send a request again.
    pub fn observed(mut self) -> Self {
        self.observed = true;
        self
    }

    pub fn history(&self) -> Vec<Attempt> {
        self.attempts.lock().expect("not poisoned").clone()
    }

    pub fn number(&self) -> u32 {
        self.attempts.lock().expect("not poisoned").len() as u32
    }

    /// Whether a different input may be tried to repair an overflow.
    pub fn can_repair(&self) -> bool {
        self.current(|attempt| {
            attempt.may_repeat()
                && (attempt.transport.is_none()
                    || attempt.class == Some(Class::ContextOverflow))
        })
    }

    pub(crate) fn current<T>(&self, f: impl FnOnce(&mut Attempt) -> T) -> T {
        let mut attempts = self.attempts.lock().expect("not poisoned");
        f(attempts.last_mut().expect("initial attempt"))
    }

    /// Reserve the next attempt, if safe and within policy. A server's
    /// minimum wait above the local cap stops automatic retry.
    pub fn retry(&self, class: Class, jitter: f64) -> Option<Duration> {
        let mut attempts = self.attempts.lock().expect("not poisoned");
        let n = attempts.len() as u32;
        let last = attempts.last_mut().expect("initial attempt");
        if last.class.is_none() && last.delivery != Delivery::Completed {
            last.class = Some(class);
        }
        if class != Class::Retryable
            || last.class != Some(Class::Retryable)
            || !last.may_repeat()
            || !self.policy.allows(n)
            || last
                .retry_after
                .is_some_and(|hint| hint > self.policy.max_delay)
        {
            return None;
        }
        let delay = self.policy.delay_with_hint(n, jitter, last.retry_after);
        attempts.push(Attempt {
            reason: AttemptReason::Backoff,
            ..Attempt::default()
        });
        Some(delay)
    }

    fn immediate(&self, attempts: &[Attempt]) -> bool {
        let last = attempts.last().expect("initial attempt");
        !self.observed
            && self.policy.allows(attempts.len() as u32)
            && last.delivery == Delivery::Rejected
            && last.retry_after.is_none_or(|hint| hint.is_zero())
    }

    /// Consume the proof and the next attempt in a single decision.
    pub(crate) fn http_fallback(&self) -> Option<u64> {
        let mut attempts = self.attempts.lock().expect("not poisoned");
        let last = attempts.last()?;
        let generation = last.upgrade_generation?;
        if !self.immediate(&attempts)
            || last.transport != Some(TransportKind::WebSocket)
            || last.code.is_some()
            || last.retry_after.is_some()
        {
            return None;
        }
        attempts.push(Attempt {
            reason: AttemptReason::HttpFallback,
            ..Attempt::default()
        });
        Some(generation)
    }

    pub(crate) fn can_recover(&self) -> bool {
        self.immediate(&self.attempts.lock().expect("not poisoned"))
    }

    pub(crate) fn recover(&self, reason: AttemptReason) -> bool {
        let mut attempts = self.attempts.lock().expect("not poisoned");
        if !self.immediate(&attempts) {
            return false;
        }
        attempts.push(Attempt {
            reason,
            ..Attempt::default()
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepted_or_ambiguous_delivery_blocks_even_a_retryable_hint() {
        for phase in [
            Delivery::Dispatched,
            Delivery::Accepted,
            Delivery::Completed,
            Delivery::Ambiguous,
        ] {
            let budget = AttemptBudget::default();
            budget.current(|attempt| attempt.delivery = phase);
            assert!(!budget.recover(AttemptReason::FullResend));
            assert_eq!(budget.retry(Class::Retryable, 0.0), None);
            assert!(!budget.can_repair());
        }
    }

    #[test]
    fn a_typed_refusal_cannot_be_overridden_by_a_caller_or_overflow_text() {
        let budget = AttemptBudget::default();
        budget.current(|attempt| {
            attempt.delivery = Delivery::Rejected;
            attempt.transport = Some(TransportKind::Http);
            attempt.status = Some(401);
            attempt.class = Some(Class::Fatal);
        });
        assert!(!budget.can_repair());
        assert_eq!(budget.retry(Class::Retryable, 0.0), None);
        assert_eq!(budget.history()[0].class, Some(Class::Fatal));
    }

    #[test]
    fn an_unaffordable_hint_stops_the_retry() {
        let budget = AttemptBudget::default();
        budget.current(|attempt| {
            attempt.retry_after = Some(Duration::from_secs(61))
        });
        assert_eq!(budget.retry(Class::Retryable, 0.0), None);
        assert_eq!(budget.number(), 1);
    }

    #[test]
    fn recovery_and_backoff_share_a_limit() {
        let budget = AttemptBudget::default();
        let transport = budget.clone();
        transport.current(|attempt| attempt.delivery = Delivery::Rejected);
        assert!(transport.recover(AttemptReason::Reconnect));
        let wait = Duration::from_secs(12);
        transport.current(|attempt| {
            attempt.delivery = Delivery::Rejected;
            attempt.retry_after = Some(wait);
        });
        assert_eq!(budget.retry(Class::Retryable, 0.0), Some(wait));
        assert_eq!(budget.history()[2].retry_after, None);
        transport.current(|attempt| attempt.delivery = Delivery::Rejected);
        assert!(!transport.recover(AttemptReason::FullResend));
        assert_eq!(budget.retry(Class::Retryable, 0.0), None);
        assert_eq!(budget.number(), 3);
    }
}

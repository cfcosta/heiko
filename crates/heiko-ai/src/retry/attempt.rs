//! One budget per logical inference input. A protocol recovery consumes
//! the same capacity as a delayed retry in the runner.

use std::{
    io,
    sync::{
        Arc,
        Mutex,
        OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use tokio::{sync::Notify, time::Instant};

use super::{Class, Quota, Recovery, RetryPolicy, activity::Activity};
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
    /// Original delay requested by the provider, before reading an error body.
    pub retry_after: Option<Duration>,
    /// Earliest retry on Tokio's monotonic clock, if representable.
    pub retry_at: Option<Instant>,
    /// A reserved retry cannot dispatch before this instant. Includes jitter.
    pub not_before: Option<Instant>,
    /// The client's retry quota denied a further attempt. The original
    /// failure and delivery evidence remain on this record.
    pub retry_limited: bool,
    /// Time queued before this transport dispatched the request.
    pub queued_for: Duration,
    /// Time from transport entry to evidence the provider accepted it.
    pub accepted_after: Option<Duration>,
    /// Time to first nonempty text, reasoning or tool output.
    pub first_output_after: Option<Duration>,
    /// End of the attempt, including admission and consumer pauses on
    /// pull-based streams. Excludes backoff before the next attempt.
    pub elapsed: Option<Duration>,
    /// Response body or WebSocket text bytes received before termination.
    /// Excludes headers, encryption and control frames.
    pub response_bytes: usize,
    /// The request was abandoned before a terminal event.
    pub cancelled: bool,
    /// The actionable refusal for this request, independent of other
    /// requests on the same account.
    pub recovery: Option<Recovery>,
    pub class: Option<Class>,
}

impl Attempt {
    pub(crate) fn hint(&mut self, delay: Option<Duration>) {
        self.retry_after = delay;
        self.retry_at = delay.and_then(|wait| Instant::now().checked_add(wait));
    }

    pub(crate) fn refusal(&mut self, refusal: &Refusal) {
        self.recovery = Some(refusal.recovery);
        self.status = refusal.status.or(self.status);
        if let Some(id) = &refusal.request_id {
            self.request_id = Some(id.clone());
        }
        self.code = refusal.code.clone();
    }

    fn may_repeat(&self) -> bool {
        self.delivery == Delivery::Rejected
            || (self.delivery == Delivery::Preparing
                && self.transport.is_none())
    }
}

/// Give each independent request its own budget. Pass clones to the
/// transport and retain the original to inspect the whole attempt history.
/// The first attempt counts even when retries are disabled.
///
/// Collect one logical input with a total deadline. The built-in providers
/// track each attempt, including a reconnect or an HTTP fallback. Inspect
/// the final message's stop reason before using any tool calls. A valid
/// event sequence can also report an error.
///
/// ```no_run
/// use std::time::Duration;
/// use futures_util::StreamExt;
/// use heiko_ai::{
///     event::{Accumulator, GrammarError},
///     history::Transcript,
///     llm::LlmSession,
///     message::{AssistantMessage, Timestamp},
///     retry::{Attempt, AttemptBudget},
/// };
/// use tokio::time::Instant;
///
/// async fn turn(
///     session: &mut dyn LlmSession,
///     input: &Transcript,
///     timestamp: Timestamp,
/// ) -> Result<(AssistantMessage, Vec<Attempt>), GrammarError> {
///     let budget = AttemptBudget::default()
///         .with_deadline(Instant::now() + Duration::from_secs(90));
///     let mut events = session.respond_history(input, timestamp, &budget);
///     let mut answer = Accumulator::new();
///     while let Some(event) = events.next().await {
///         answer.push(event)?;
///     }
///     drop(events);
///     budget.wait_for_idle().await;
///     Ok((answer.finish()?, budget.history()))
/// }
/// ```
#[derive(Clone, Debug)]
pub struct AttemptBudget {
    policy: RetryPolicy,
    observed: bool,
    deadline: Option<Instant>,
    shared: Arc<Shared>,
}

#[derive(Debug)]
struct Shared {
    attempts: Mutex<Vec<Attempt>>,
    /// Bound by the first built-in transport. A switch to HTTP may
    /// neither reset the limit nor spend another account's capacity.
    quota: OnceLock<Quota>,
    active: AtomicUsize,
    idle: Notify,
}

/// Follows a request through the driver, including work that outlives
/// the consumer (a Lite interrupt or a small HTTP/1.1 tail).
#[derive(Debug)]
pub(crate) struct InFlight(Arc<Shared>);

impl Drop for InFlight {
    fn drop(&mut self) {
        if self.0.active.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.0.idle.notify_waiters();
        }
    }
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
            deadline: None,
            shared: Arc::new(Shared {
                attempts: Mutex::new(vec![Attempt::default()]),
                quota: OnceLock::new(),
                active: AtomicUsize::new(0),
                idle: Notify::new(),
            }),
        }
    }

    /// An observer admits every attempt individually. A transport must
    /// return to that observer before it can send a request again.
    pub fn observed(mut self) -> Self {
        self.observed = true;
        self
    }

    /// Set the absolute Tokio deadline of this input and all its attempts.
    /// A subsequent call can only shorten it. Configure the budget before
    /// passing clones to observers or transports.
    pub fn with_deadline(mut self, at: Instant) -> Self {
        self.deadline =
            Some(self.deadline.map_or(at, |previous| previous.min(at)));
        self
    }

    /// The absolute deadline shared by retries and transport recoveries.
    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// Has this input run out of time, including any wait between polls?
    pub fn expired(&self) -> bool {
        self.deadline.is_some_and(|at| at <= Instant::now())
    }

    /// Check again on entry. An already ready future (including one that
    /// writes a request) must not win against a deadline in the past.
    pub(crate) async fn until_deadline<F: Future>(
        &self,
        operation: F,
    ) -> io::Result<F::Output> {
        let Some(at) = self.deadline else {
            return Ok(operation.await);
        };
        if Instant::now() < at {
            tokio::select! {
                biased;
                _ = tokio::time::sleep_until(at) => {}
                result = operation => return Ok(result),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "inference deadline exceeded",
        ))
    }

    pub(super) fn in_flight(&self) -> InFlight {
        self.shared.active.fetch_add(1, Ordering::AcqRel);
        InFlight(self.shared.clone())
    }

    /// After dropping or finishing a response, wait for the built-in
    /// transports to release its local work. This includes an outstanding
    /// Lite interrupt and the bounded HTTP/1.1 drain. It does not wait
    /// for idle sockets to close or confirm that remote billing stopped.
    ///
    /// A polled HTTP turn with an absolute deadline also releases its
    /// work at expiry, even between polls. Drop any stream you no longer
    /// need. An unused budget returns immediately. A later retry
    /// or a custom adapter can start new work after this returns.
    pub async fn wait_for_idle(&self) {
        loop {
            // Register before testing the count so the final drop cannot
            // race this check. A waiter never holds a transport permit.
            let idle = self.shared.idle.notified();
            if self.shared.active.load(Ordering::Acquire) == 0 {
                return;
            }
            idle.await;
        }
    }

    pub fn history(&self) -> Vec<Attempt> {
        self.shared.attempts.lock().expect("not poisoned").clone()
    }

    pub fn number(&self) -> u32 {
        self.shared.attempts.lock().expect("not poisoned").len() as u32
    }

    /// Whether a different input may be tried to repair an overflow.
    pub fn can_repair(&self) -> bool {
        self.can_repair_at(Instant::now())
    }

    pub(crate) fn can_repair_at(&self, now: Instant) -> bool {
        self.current(|attempt| {
            self.deadline.is_none_or(|at| now < at)
                && attempt.may_repeat()
                && (attempt.transport.is_none()
                    || attempt.class == Some(Class::ContextOverflow))
        })
    }

    /// Claiming the slot and identifying its position are one operation.
    pub(super) fn claim(
        &self,
        kind: TransportKind,
        quota: &Quota,
    ) -> Result<u32, &'static str> {
        let mut attempts = self.shared.attempts.lock().expect("not poisoned");
        let record = attempts.last_mut().expect("initial attempt");
        if record.transport.is_some()
            || record.delivery != Delivery::Preparing
            || record.class.is_some()
        {
            return Err("inference attempt budget already used");
        }
        if record.not_before.is_some_and(|at| Instant::now() < at) {
            return Err("inference retry backoff has not elapsed");
        }
        self.shared.quota.get_or_init(|| quota.clone());
        record.transport = Some(kind);
        Ok(attempts.len() as u32)
    }

    pub(crate) fn current<T>(&self, f: impl FnOnce(&mut Attempt) -> T) -> T {
        let mut attempts = self.shared.attempts.lock().expect("not poisoned");
        f(attempts.last_mut().expect("initial attempt"))
    }

    /// Commit every kind of extra send here, after checking its evidence.
    /// A denied quota reservation is terminal even if the bucket refills.
    fn reserve(
        &self,
        attempts: &mut Vec<Attempt>,
        next: Attempt,
        now: Instant,
    ) -> Option<u32> {
        let n = attempts.len() as u32;
        let last = attempts.last_mut()?;
        if !last.may_repeat()
            || !self.policy.allows(n)
            || self
                .deadline
                .is_some_and(|at| next.not_before.unwrap_or(now) >= at)
        {
            return None;
        }
        if last.retry_limited
            || self
                .shared
                .quota
                .get()
                .is_some_and(|quota| !quota.take(now))
        {
            last.retry_limited = true;
            return None;
        }
        attempts.push(next);
        Some(n + 1)
    }

    /// Reserve the next attempt, if safe and within policy. A server's
    /// minimum wait above the local cap stops automatic retry. Sleep
    /// for the returned delay before starting the next attempt. An early
    /// call to a built-in transport fails locally and leaves the slot free.
    pub fn retry(&self, class: Class, jitter: f64) -> Option<Duration> {
        self.retry_at(class, jitter, Instant::now())
            .map(|(_, delay)| delay)
    }

    pub(crate) fn retry_at(
        &self,
        class: Class,
        jitter: f64,
        now: Instant,
    ) -> Option<(u32, Duration)> {
        let mut attempts = self.shared.attempts.lock().expect("not poisoned");
        let n = attempts.len() as u32;
        let last = attempts.last_mut().expect("initial attempt");
        // An unused reservation cannot supersede its own backoff.
        if last.transport.is_none() && self.shared.quota.get().is_some() {
            return None;
        }
        if last.transport.is_some()
            && (last.elapsed.is_none() || !last.may_repeat())
        {
            return None;
        }
        if last.class.is_none() && last.delivery != Delivery::Completed {
            last.class = Some(class);
        }
        if class != Class::Retryable
            || last.class != Some(Class::Retryable)
            || last
                .retry_after
                .is_some_and(|hint| hint > self.policy.max_delay)
        {
            return None;
        }
        let remaining = last
            .retry_at
            .map(|at| at.saturating_duration_since(now))
            .or(last.retry_after);
        let delay = self.policy.delay_with_hint(n, jitter, remaining);
        let attempt = self.reserve(
            &mut attempts,
            Attempt {
                reason: AttemptReason::Backoff,
                not_before: Some(now.checked_add(delay)?),
                ..Attempt::default()
            },
            now,
        )?;
        Some((attempt, delay))
    }

    /// Only the owner of a settled socket refusal may replace it, and
    /// only with the recovery justified by that refusal. The replacement
    /// goes directly to its driver, with no unclaimed slot in between.
    fn replace<T>(
        &self,
        owner: u32,
        transport: TransportKind,
        decide: impl FnOnce(&Attempt) -> Option<(AttemptReason, T)>,
    ) -> Option<(Activity, T)> {
        let mut attempts = self.shared.attempts.lock().expect("not poisoned");
        let last = attempts.last()?;
        if self.observed
            || owner != attempts.len() as u32
            || last.transport != Some(TransportKind::WebSocket)
            || last.elapsed.is_none()
            || last.retry_after.is_some_and(|delay| !delay.is_zero())
        {
            return None;
        }
        let (reason, value) = decide(last)?;
        let number = self.reserve(
            &mut attempts,
            Attempt {
                transport: Some(transport),
                reason,
                ..Attempt::default()
            },
            Instant::now(),
        )?;
        Some((Activity::new(self.clone(), number), value))
    }

    pub(crate) fn http_fallback(&self, owner: u32) -> Option<(Activity, u64)> {
        self.replace(owner, TransportKind::Http, |last| {
            let generation = last.upgrade_generation?;
            (last.code.is_none() && last.retry_after.is_none())
                .then_some((AttemptReason::HttpFallback, generation))
        })
    }

    pub(crate) fn can_recover(&self) -> bool {
        let attempts = self.shared.attempts.lock().expect("not poisoned");
        let last = attempts.last().expect("initial attempt");
        !self.observed
            && !self.expired()
            && self.policy.allows(attempts.len() as u32)
            && last.delivery == Delivery::Rejected
            && last.retry_after.is_none_or(|delay| delay.is_zero())
            && last.socket_recovery().is_some()
    }

    pub(super) fn recover(&self, owner: u32) -> Option<Activity> {
        self.replace(owner, TransportKind::WebSocket, |last| {
            Some((last.socket_recovery()?, ()))
        })
        .map(|(activity, ())| activity)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{retry::AttemptOutcome, ws::proto::lane};

    fn socket(budget: &AttemptBudget) -> Activity {
        Activity::claim(
            budget.clone(),
            TransportKind::WebSocket,
            &Quota::new(None),
        )
        .unwrap()
    }

    fn refused(activity: &mut Activity, code: &str) {
        activity.dispatch();
        activity
            .finish_with(|a| a.stream_error(Class::Fatal, Some(code), None));
    }

    #[test]
    fn only_an_authorized_fallback_spends_the_shared_token() {
        let quota = Quota::new(Some(crate::retry::RetryRate {
            burst: 1,
            per_second: 0,
        }));
        let refused = || {
            let budget = AttemptBudget::default();
            let mut activity = Activity::claim(
                budget.clone(),
                TransportKind::WebSocket,
                &quota,
            )
            .unwrap();
            activity.finish_with(|record| {
                record.upgrade_generation = Some(15);
                AttemptOutcome::Rejected(Class::Fatal)
            });
            budget
        };
        let first = refused();
        assert!(first.http_fallback(2).is_none());
        let (mut post, generation) = first.http_fallback(1).unwrap();
        assert_eq!(generation, 15);
        post.finish(AttemptOutcome::Rejected(Class::Retryable));
        assert_eq!(first.retry(Class::Retryable, 0.), None);
        assert!(first.history()[1].retry_limited);
        let other = refused();
        assert!(other.http_fallback(1).is_none());
        assert_eq!(other.number(), 1);
        assert!(other.history()[0].retry_limited);
    }

    #[test]
    fn accepted_or_ambiguous_delivery_blocks_even_a_retryable_hint() {
        for phase in [
            Delivery::Dispatched,
            Delivery::Accepted,
            Delivery::Completed,
            Delivery::Ambiguous,
        ] {
            let budget = AttemptBudget::default();
            let mut activity = socket(&budget);
            refused(&mut activity, lane::PREVIOUS_RESPONSE_NOT_FOUND);
            budget.current(|attempt| attempt.delivery = phase);
            assert!(budget.recover(1).is_none());
            assert_eq!(budget.retry(Class::Retryable, 0.0), None);
            assert!(!budget.can_repair());
        }
    }

    #[test]
    fn a_typed_refusal_cannot_be_overridden_by_a_caller_or_overflow_text() {
        let budget = AttemptBudget::default();
        let mut activity = Activity::claim(
            budget.clone(),
            TransportKind::Http,
            &Quota::new(None),
        )
        .unwrap();
        activity.finish_with(|attempt| {
            attempt.status = Some(401);
            AttemptOutcome::Rejected(Class::Fatal)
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
        heiko_testing::block_on(async {
            let budget = AttemptBudget::default();
            let mut activity = socket(&budget);
            refused(&mut activity, lane::CONNECTION_LIMIT_REACHED);
            assert!(activity.recover());
            assert_eq!(budget.history()[1].reason, AttemptReason::Reconnect);
            let wait = Duration::from_secs(12);
            activity.finish_with(|record| {
                record.hint(Some(wait));
                AttemptOutcome::Rejected(Class::Retryable)
            });
            assert_eq!(budget.retry(Class::Retryable, 0.0), Some(wait));
            assert_eq!(budget.history()[2].retry_after, None);
            assert!(budget.recover(2).is_none());
            assert_eq!(budget.retry(Class::Retryable, 0.0), None);
            assert_eq!(budget.number(), 3);
            tokio::time::advance(wait).await;
            let mut last = socket(&budget);
            refused(&mut last, lane::PREVIOUS_RESPONSE_NOT_FOUND);
            assert!(!last.recover());
            assert_eq!(budget.retry(Class::Retryable, 0.), None);
        });
    }

    #[test]
    fn a_settled_owner_cannot_change_its_record_or_its_successor() {
        for replacement in [true, false] {
            let budget = AttemptBudget::default();
            let mut old = socket(&budget);
            refused(&mut old, lane::CONNECTION_LIMIT_REACHED);
            let next = replacement.then(|| budget.recover(1).unwrap());
            let before = budget.history();

            old.received(128);
            old.dispatch();
            assert!(!old.acknowledge());
            assert!(!old.observe(&crate::event::AssistantEvent::TextDelta {
                index: 0,
                delta: "late".into(),
            }));
            old.finish(AttemptOutcome::Completed);
            drop(old);
            assert_eq!(budget.history(), before);

            if let Some(mut next) = next {
                next.dispatch();
                assert!(next.acknowledge());
                next.finish(AttemptOutcome::Completed);
                assert_eq!(budget.history()[1].delivery, Delivery::Completed);
            }
        }
    }

    #[test]
    fn only_the_owner_can_act_on_the_latest_refusal() {
        let budget = AttemptBudget::default();
        let mut first = socket(&budget);
        refused(&mut first, lane::CONNECTION_LIMIT_REACHED);
        let mut second = budget.recover(1).unwrap();
        refused(&mut second, lane::PREVIOUS_RESPONSE_NOT_FOUND);
        assert!(!first.recover());
        assert_eq!(budget.number(), 2);
        assert!(second.recover());
        assert_eq!(budget.history()[2].reason, AttemptReason::FullResend);
        refused(&mut second, lane::CONNECTION_LIMIT_REACHED);
        assert!(!second.recover());
        assert_eq!(budget.number(), 3);
    }

    #[test]
    fn no_attempt_or_context_repair_outlives_the_deadline() {
        heiko_testing::block_on(async {
            let at = Instant::now() + Duration::from_secs(2);
            let budget = AttemptBudget::default()
                .with_deadline(at)
                .with_deadline(at + Duration::from_secs(1));
            assert_eq!(budget.deadline(), Some(at));
            let mut activity = socket(&budget);
            activity.finish_with(|attempt| {
                attempt.hint(Some(Duration::from_secs(2)));
                attempt.code =
                    Some(lane::PREVIOUS_RESPONSE_NOT_FOUND.to_owned());
                AttemptOutcome::Rejected(Class::Retryable)
            });
            assert_eq!(budget.retry(Class::Retryable, 0.), None);
            budget.current(|attempt| attempt.hint(None));
            assert!(budget.can_recover());
            tokio::time::sleep_until(at).await;
            assert!(!activity.recover());
            assert_eq!(budget.retry(Class::Retryable, 0.), None);
            assert!(!budget.can_repair());
            assert_eq!(budget.number(), 1);
        });
    }
}

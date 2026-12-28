//! Shared admission and accounting for inference attempts in one agent run.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use heiko_ai_types::message::Usage;
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::{Instant, sleep_until},
};
use tokio_util::sync::CancellationToken;

use crate::inference_trace::RestoredBudget;

/// Validated concurrency ceiling (`1..=Semaphore::MAX_PERMITS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct BoundedConcurrency(usize);

impl BoundedConcurrency {
    pub const MAX: usize = Semaphore::MAX_PERMITS;

    pub fn new(value: usize) -> Result<Self, String> {
        if value == 0 {
            return Err("max_concurrency must be positive".into());
        }
        if value > Self::MAX {
            return Err("max_concurrency exceeds semaphore capacity".into());
        }
        Ok(Self(value))
    }

    pub const fn get(self) -> usize {
        self.0
    }
}

/// Validated wall-time timeout guaranteed to fit in a monotonic deadline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct BoundedTimeout(Duration);

impl BoundedTimeout {
    /// Upper bound guaranteed to add safely to `tokio::time::Instant::now()`.
    pub const MAX: Duration = Duration::from_secs(365 * 24 * 60 * 60);

    pub fn new(value: Duration) -> Result<Self, String> {
        if value > Self::MAX {
            return Err("timeout cannot be represented as a deadline".into());
        }
        Ok(Self(value))
    }

    pub const fn get(self) -> Duration {
        self.0
    }
}

/// Validated finite, strictly positive USD cost ceiling.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct PositiveFiniteUsd(f64);

impl PositiveFiniteUsd {
    pub fn new(value: f64) -> Result<Self, String> {
        if !value.is_finite() || value <= 0.0 {
            return Err("max_cost_usd must be finite and positive".into());
        }
        Ok(Self(value))
    }

    pub const fn get(self) -> f64 {
        self.0
    }
}

/// Limits shared by every inference attempt in an agent run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    pub max_calls: usize,
    pub max_concurrency: BoundedConcurrency,
    pub timeout: BoundedTimeout,
    pub max_tokens: Option<u64>,
    pub max_cost_usd: Option<PositiveFiniteUsd>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_calls: 16,
            max_concurrency: BoundedConcurrency(4),
            timeout: BoundedTimeout(Duration::from_secs(60)),
            max_tokens: Some(100_000),
            max_cost_usd: Some(PositiveFiniteUsd(1.0)),
        }
    }
}

/// A point-in-time view of admitted attempts and reported usage.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub calls: usize,
    pub in_flight: usize,
    pub usage: Usage,
}

#[derive(Debug, Default)]
struct State {
    calls: usize,
    in_flight: usize,
    usage: Usage,
    incomplete_attempt: bool,
}

/// One budget shared across scripts and retries in an agent run.
#[derive(Debug)]
pub struct Budget {
    limits: Limits,
    deadline: Instant,
    slots: Arc<Semaphore>,
    state: Mutex<State>,
}

impl Budget {
    /// Creates a budget. A zero call limit is valid and disables admissions.
    pub fn new(limits: Limits) -> Arc<Self> {
        Self::restored(limits, RestoredBudget::default())
    }

    /// Restores persisted allowances; the monotonic deadline starts now.
    pub fn restored(limits: Limits, restored: RestoredBudget) -> Arc<Self> {
        let deadline = Instant::now()
            .checked_add(limits.timeout.get())
            .expect("BoundedTimeout fits in a monotonic deadline");
        Arc::new(Self {
            limits,
            deadline,
            slots: Arc::new(Semaphore::new(limits.max_concurrency.get())),
            state: Mutex::new(State {
                calls: restored.calls,
                usage: restored.usage,
                incomplete_attempt: restored.incomplete_attempt,
                ..State::default()
            }),
        })
    }

    /// Waits for a slot, then atomically checks limits and counts one attempt.
    pub async fn admit(
        self: &Arc<Self>,
        cancel: &CancellationToken,
    ) -> Result<Permit, String> {
        let slot = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err("inference cancelled".into()),
            _ = sleep_until(self.deadline) => return Err("inference deadline reached".into()),
            slot = self.slots.clone().acquire_owned() =>
                slot.map_err(|_| "inference semaphore closed")?,
        };
        let mut state = self.state.lock().unwrap();
        // Recheck after acquiring: a waiter must not consume a call when a
        // preceding in-flight attempt exhausts usage or the deadline passes.
        if cancel.is_cancelled() {
            return Err("inference cancelled".into());
        }
        if Instant::now() >= self.deadline {
            return Err("inference deadline reached".into());
        }
        if state.incomplete_attempt {
            return Err(
                "incomplete inference budget; use a new run or fork".into()
            );
        }
        if state.calls >= self.limits.max_calls {
            return Err("inference call limit reached".into());
        }
        let tokens = state
            .usage
            .input
            .saturating_add(state.usage.output)
            .saturating_add(state.usage.cache_read)
            .saturating_add(state.usage.cache_write);
        if self.limits.max_tokens.is_some_and(|max| tokens >= max) {
            return Err("inference token limit reached".into());
        }
        if self
            .limits
            .max_cost_usd
            .is_some_and(|max| state.usage.cost.total >= max.get())
        {
            return Err("inference cost limit reached".into());
        }
        state.calls += 1;
        state.in_flight += 1;
        Ok(Permit {
            budget: self.clone(),
            _slot: slot,
        })
    }

    /// Reads the counters and reported usage together.
    pub fn snapshot(&self) -> Snapshot {
        let state = self.state.lock().unwrap();
        Snapshot {
            calls: state.calls,
            in_flight: state.in_flight,
            usage: state.usage.clone(),
        }
    }

    /// The configured limits for this budget.
    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// Shared deadline for admission, provider work, and answer validation.
    pub fn deadline(&self) -> Instant {
        self.deadline
    }

    /// Prevent more attempts if a terminal trace cannot be stored.
    pub fn block_incomplete(&self) {
        self.state.lock().unwrap().incomplete_attempt = true;
    }
}

/// One admitted attempt; dropping or reporting it frees its concurrency slot.
#[derive(Debug)]
pub struct Permit {
    budget: Arc<Budget>,
    _slot: OwnedSemaphorePermit,
}

impl Permit {
    /// Adds the attempt's reported usage once and releases the permit.
    pub fn report(self, usage: &Usage) {
        self.budget.state.lock().unwrap().usage += usage;
    }

    /// Stop later admissions when this attempt has no final SDK usage.
    pub fn block_incomplete(&self) {
        self.budget.block_incomplete();
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.budget.state.lock().unwrap().in_flight -= 1;
    }
}

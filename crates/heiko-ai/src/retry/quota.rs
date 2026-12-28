//! Extra sends share capacity across the clients' simultaneous turns.
//! A successful first attempt never touches the token bucket.

use std::sync::{Arc, Mutex};

use tokio::time::Instant;

/// Per-client token bucket for retry reservations, including protocol
/// recovery and fallback. Initial requests do not spend tokens. Set
/// the relevant HTTP or WebSocket limit to `None` to use only per-turn
/// policy. A zero burst disables extra sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryRate {
    /// Maximum saved tokens. A new client starts full.
    pub burst: u32,
    /// Refill continuously at this many tokens per second. Zero never refills.
    pub per_second: u32,
}

impl Default for RetryRate {
    fn default() -> Self {
        Self {
            burst: 16,
            per_second: 4,
        }
    }
}

// One billion subunits per token make partial refills exact even on
// frequent denials. The largest u32 burst fits in a u64.
const TOKEN: u64 = 1_000_000_000;

#[derive(Debug)]
struct Bucket {
    rate: RetryRate,
    credit: u64,
    last: Instant,
}

impl Bucket {
    fn take(&mut self, now: Instant) -> bool {
        if now > self.last {
            let elapsed = now.duration_since(self.last).as_nanos();
            self.last = now;
            let earned = elapsed * u128::from(self.rate.per_second);
            let max = u64::from(self.rate.burst) * TOKEN;
            self.credit =
                (u128::from(self.credit) + earned).min(u128::from(max)) as u64;
        }
        let Some(left) = self.credit.checked_sub(TOKEN) else {
            return false;
        };
        self.credit = left;
        true
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Quota(Option<Arc<Mutex<Bucket>>>);

impl Quota {
    pub(crate) fn new(rate: Option<RetryRate>) -> Self {
        Self(rate.map(|rate| {
            Arc::new(Mutex::new(Bucket {
                rate,
                credit: u64::from(rate.burst) * TOKEN,
                last: Instant::now(),
            }))
        }))
    }

    pub(super) fn take(&self, now: Instant) -> bool {
        self.0
            .as_ref()
            .is_none_or(|bucket| bucket.lock().expect("not poisoned").take(now))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn denied_reservations_carry_fractional_credit_and_idle_time_is_capped() {
        let start = Instant::now();
        let mut bucket = Bucket {
            rate: RetryRate {
                burst: 2,
                per_second: 4,
            },
            credit: 2 * TOKEN,
            last: start,
        };
        assert!(bucket.take(start));
        assert!(bucket.take(start));
        for ms in 0..250 {
            assert!(!bucket.take(start + Duration::from_millis(ms)));
        }
        assert!(bucket.take(start + Duration::from_millis(250)));
        assert!(!bucket.take(start));
        let long = start + Duration::from_secs(1_000_000_000);
        assert!(bucket.take(long));
        assert!(bucket.take(long));
        assert!(!bucket.take(long));
    }

    #[test]
    fn cloned_clients_share_tokens_and_other_clients_are_independent() {
        let rate = Some(RetryRate {
            burst: 1,
            per_second: 0,
        });
        let a = Quota::new(rate);
        let b = Quota::new(rate);
        assert!(a.clone().take(Instant::now()));
        assert!(!a.take(Instant::now()));
        assert!(b.take(Instant::now()));
        assert!(Quota::new(None).take(Instant::now()));
        let off = Quota::new(Some(RetryRate {
            burst: 0,
            per_second: u32::MAX,
        }));
        assert!(!off.take(Instant::now()));
    }
}

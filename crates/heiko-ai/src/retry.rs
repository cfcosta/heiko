//! Retry policy and inference delivery across providers.
//!
//! Classification and delay calculation are pure. Callers supply jitter
//! and can inject the wall clock for dated retry hints. Optional deadlines
//! in the shared budget use Tokio’s monotonic clock.
//!
//! [`AttemptBudget`] tracks delivery, protocol recovery and backoff for
//! one input. The caller reserves a fresh budget after a context rewrite.
//!
//! ## Classification table
//!
//! [`classify`] looks at an OpenAI error's `code`, then its `type`
//! (called `kind` here to avoid shadowing Rust's `type` keyword), then
//! its HTTP status, in that order: **the first one that is on a known
//! list decides the class.** An unknown `code` falls through to `kind`;
//! an unknown `kind` falls through to `status`; an unknown or absent
//! `status` is [`Class::Fatal`]. This mirrors OpenAI's own error shape,
//! where `code` is the most specific field and is often `null`, `type`
//! is a coarser category, and the HTTP status is the fallback every
//! client can read even from a body it does not otherwise understand.
//!
//! We classify on `code` and `status` only, never on message text. pi's
//! retry classifier matches loose regexes over error text, where a bare
//! `500` anywhere in a message counts (`packages/ai/src/utils/retry.ts:26`,
//! see `docs/reference/pi-audit.md`). That misfires on quoted error text
//! ("the model said 500 things") and can't tell `rate_limit_exceeded`
//! (retry) from `insufficient_quota` (both HTTP 429, but quota failures
//! never succeed on retry).
//!
//! `code` (most specific, checked first):
//!
//! | `code`                       | Class            | Why                                                             |
//! | ----------------------------- | ---------------- | ---------------------------------------------------------------- |
//! | `rate_limit_exceeded`         | Retryable        | A transient per-request/per-minute throttle.                    |
//! | `server_error`                | Retryable        | OpenAI's generic server-side failure code.                      |
//! | `context_length_exceeded`     | ContextOverflow  | The input no longer fits; retrying as-is never helps.           |
//! | `insufficient_quota`          | Fatal            | Billing/quota exhausted; retrying never helps (pi's known bug). |
//! | `billing_not_active`          | Fatal            | Account billing issue; not transient.                           |
//! | `billing_hard_limit_reached`  | Fatal            | Hard spend limit; not transient.                                |
//! | `account_deactivated`         | Fatal            | Account state issue; not transient.                             |
//! | `invalid_api_key`             | Fatal            | Credential issue; retrying with the same key never helps.       |
//! | `subscription_sharing_*`, `chatpass_v2_*` | per [`Recovery::of_code`] | ChatGPT plan usage: only the "retry later" codes retry; a usage limit never does. |
//!
//! `kind` (the error's `type` field, checked when `code` is absent or
//! unknown):
//!
//! | `kind`                 | Class     | Why                                                    |
//! | ----------------------- | --------- | ------------------------------------------------------- |
//! | `server_error`          | Retryable | Same rationale as the `server_error` code.             |
//! | `api_error`             | Retryable | OpenAI's other generic server-side category.           |
//! | `invalid_request_error` | Fatal     | A malformed request; retrying the same body never helps. |
//!
//! `status` (checked when neither `code` nor `kind` is known):
//!
//! | HTTP status   | Class     | Why                                                                 |
//! | ------------- | --------- | -------------------------------------------------------------------- |
//! | 408           | Retryable | Request timeout.                                                    |
//! | 429           | Retryable | Rate limiting when no more specific `code` distinguishes it from quota. |
//! | 500-599       | Retryable | Server-side failure.                                                |
//! | other 4xx     | Fatal     | Client-side error; the same request will fail again.                |
//! | 409           | Fatal     | OpenAI's retry guidance covers 429 and 5xx only; a conflict here is treated like any other 4xx. |
//! | none of these | Fatal     | Nothing tells us it is safe to retry.                                |
//!
//! Classification alone cannot authorize a second generation. For example,
//! a lost response after dispatch is ambiguous even if the transport has
//! emitted no events. The HTTP adapters check for explicit refusals and
//! evidence of generation before setting delivery. [`AttemptBudget::retry`]
//! also checks the recorded result, deadline, policy, server hints and
//! the client's shared retry rate. A generic 5xx classification alone
//! never makes an ambiguous POST safe to repeat.

use std::time::Duration;

pub(crate) mod activity;
mod attempt;
mod outcome;
mod quota;
pub(crate) use attempt::InFlight;
pub use attempt::{
    Attempt,
    AttemptBudget,
    AttemptReason,
    Delivery,
    TransportKind,
};
pub(crate) use outcome::AttemptOutcome;
pub(crate) use quota::Quota;
pub use quota::RetryRate;

/// A classified failure: either an OpenAI API error, or a transport
/// failure below the API layer (connect refused, TLS, socket closed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure<'a> {
    /// An OpenAI `error` event, or the `error` object of a failed
    /// response: its `code`, its `type` (`kind`, here), and the HTTP
    /// status of the response, when known.
    Api {
        code: Option<&'a str>,
        kind: Option<&'a str>,
        status: Option<u16>,
    },
    /// A transport failure: the connection could not be made, or was
    /// lost. `before_first_event` says whether any event had already
    /// been emitted for this turn when the failure happened.
    Transport { before_first_event: bool },
}

/// The result of [`classify`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// Safe to retry with backoff.
    Retryable,
    /// The input no longer fits; compact once, then retry once (see
    /// `docs/reference/compaction.md`). Never combined with `Retryable`.
    ContextOverflow,
    /// Not safe to retry; fail the turn now.
    Fatal,
}

/// What to do after a failure.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
pub enum Recovery {
    /// A temporary failure: keep the credentials and retry with bounded
    /// backoff.
    RetryLater,
    /// The ChatGPT plan's usage limit for this app: pause requests that use
    /// the plan and link to ChatGPT Settings → Usage. Nothing says when it
    /// resets.
    UsageLimit,
    /// The credentials are not accepted: refresh them, and if that fails,
    /// sign in again with the saved client id.
    SignInAgain,
    /// Signed in, but the user did not allow plan usage: offer to enable
    /// it (sign in again asking for consent) or another way to pay.
    EnablePlanUsage,
    /// Plan usage is not available to this user, workspace, region or
    /// grant: explain it. Retrying or signing in again will not help.
    Restricted,
    /// The request is at fault (an unsupported field, tool, model or
    /// route): change it before sending it again.
    FixRequest,
    /// The OAuth client or its configuration is at fault.
    FixClient,
}

/// Only for failures known to precede dispatch. Reconnecting cannot
/// repair a malformed target, an invalid certificate or a local denial.
pub(crate) fn connect_recovery(kind: std::io::ErrorKind) -> Recovery {
    use std::io::ErrorKind;
    match kind {
        ErrorKind::InvalidInput
        | ErrorKind::InvalidData
        | ErrorKind::PermissionDenied
        | ErrorKind::Unsupported => Recovery::FixClient,
        _ => Recovery::RetryLater,
    }
}

impl Recovery {
    /// The recovery for an error `code` OpenAI documents for plan usage,
    /// as a Responses error object or a `response.failed` event carries
    /// it. `None` for codes the docs do not name.
    pub fn of_code(code: &str) -> Option<Self> {
        Some(match code {
            "subscription_sharing_user_not_eligible" => Self::Restricted,
            "subscription_sharing_usage_limit_exceeded" => Self::UsageLimit,
            "subscription_sharing_usage_unavailable"
            | "subscription_sharing_user_unavailable" => Self::RetryLater,
            "subscription_sharing_unsupported_capability"
            | "subscription_sharing_route_not_supported" => Self::FixRequest,
            "subscription_sharing_invalid_user" => Self::SignInAgain,
            "chatpass_v2_scope_not_authorized"
            | "chatpass_v2_invalid_authorization_context" => Self::Restricted,
            _ => return None,
        })
    }

    /// How the retry policy treats it: only [`Self::RetryLater`] is
    /// retried, with the policy's bounded backoff. Everything else stops
    /// the run: a usage limit must never be retried in a loop.
    pub fn class(self) -> Class {
        match self {
            Self::RetryLater => Class::Retryable,
            _ => Class::Fatal,
        }
    }

    /// The recovery for an OpenAI error, per the table in the module
    /// documentation: its `code`, then its `type` (`kind`), then its
    /// HTTP status, the first one that is known decides. With none of
    /// them known, the request is at fault.
    pub fn of_error(
        code: Option<&str>,
        kind: Option<&str>,
        status: Option<u16>,
    ) -> Self {
        code.and_then(Self::of_any_code)
            .or_else(|| kind.and_then(Self::of_kind))
            .or_else(|| status.map(Self::of_status))
            .unwrap_or(Self::FixRequest)
    }

    /// The recovery for any `code` the table names: the plan's
    /// ([`Self::of_code`]) and OpenAI's own.
    fn of_any_code(code: &str) -> Option<Self> {
        Self::of_code(code).or(match code {
            "rate_limit_exceeded" | "server_error" => Some(Self::RetryLater),
            "context_length_exceeded" => Some(Self::FixRequest),
            "insufficient_quota"
            | "billing_not_active"
            | "billing_hard_limit_reached"
            | "account_deactivated" => Some(Self::Restricted),
            "invalid_api_key" => Some(Self::SignInAgain),
            _ => None,
        })
    }

    fn of_kind(kind: &str) -> Option<Self> {
        match kind {
            "server_error" | "api_error" => Some(Self::RetryLater),
            "invalid_request_error" => Some(Self::FixRequest),
            _ => None,
        }
    }

    /// The recovery for an HTTP status with no known code or type.
    pub fn of_status(status: u16) -> Self {
        match status {
            401 => Self::SignInAgain,
            403 => Self::Restricted,
            408 | 429 => Self::RetryLater,
            500..=599 => Self::RetryLater,
            _ => Self::FixRequest,
        }
    }
}

/// Classify a failure per the table in the module documentation.
///
/// Never inspects message text, only `code`, `kind` and `status`. The
/// table is [`Recovery::of_error`]'s; this adds only the class it has no
/// recovery for, a context overflow.
pub fn classify(failure: &Failure<'_>) -> Class {
    match failure {
        Failure::Transport {
            before_first_event: true,
        } => Class::Retryable,
        Failure::Transport {
            before_first_event: false,
        } => Class::Fatal,
        Failure::Api { code, kind, status } => {
            if is_context_overflow(*code) {
                return Class::ContextOverflow;
            }
            Recovery::of_error(*code, *kind, *status).class()
        }
    }
}

/// Whether `code` says the input no longer fits. A known code decides
/// first, so it overflows whatever the `type` and status say.
pub fn is_context_overflow(code: Option<&str>) -> bool {
    code == Some("context_length_exceeded")
}

/// A uniform sample in `[0, 1)` for [`RetryPolicy::delay`]'s jitter.
/// Each call seeds a fresh `RandomState`, so callers retrying together
/// spread out.
pub fn jitter() -> f64 {
    use std::hash::BuildHasher;
    let bits = std::collections::hash_map::RandomState::new().hash_one(0u8);
    (bits >> 11) as f64 / (1u64 << 53) as f64
}

/// Bounded exponential backoff with jitter.
///
/// `max_attempts` is the total number of attempts allowed (the initial
/// attempt counts as one), matching `docs/reference/agent-loop.md`'s "3
/// attempts, 2 s base" default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    pub max_attempts: u32,
    pub base: Duration,
    pub max_delay: Duration,
}

impl Default for RetryPolicy {
    /// 3 attempts, a 2 s base, and pi's 60 s `DEFAULT_MAX_AGENT_RETRY_DELAY_MS`
    /// cap (`packages/ai/src/utils/retry.ts`).
    fn default() -> Self {
        Self {
            max_attempts: 3,
            base: Duration::from_secs(2),
            max_delay: Duration::from_secs(60),
        }
    }
}

impl RetryPolicy {
    /// The deterministic upper bound for `attempt` (1-based): `base *
    /// 2^(attempt - 1)`, capped at `max_delay`. Saturates instead of
    /// overflowing, and is cheap for any `attempt` up to `u32::MAX`:
    /// one nanosecond reaches the maximum after 94 doublings. Bound
    /// the work even when doubling a zero base.
    fn cap_for_attempt(&self, attempt: u32) -> Duration {
        let exponent = attempt.saturating_sub(1);
        let mut cap = self.base;
        for _ in 0..exponent.min(Duration::MAX.as_nanos().ilog2() + 1) {
            if cap >= self.max_delay {
                return self.max_delay;
            }
            cap = cap.saturating_mul(2);
        }
        cap.min(self.max_delay)
    }

    /// Delay before retry number `attempt` (1-based), given a jitter
    /// sample in `[0, 1)`.
    ///
    /// Uses "full jitter" (the AWS Architecture Blog's term): the delay
    /// is drawn uniformly from `[0, cap]`, where `cap` is
    /// `Self::cap_for_attempt`. `jitter` is that uniform sample,
    /// already scaled to `[0, 1)`; the caller supplies it so this
    /// function stays deterministic. `jitter` is clamped to `[0, 1]`
    /// defensively, so a caller-supplied `1.0` or a value outside range
    /// never panics or exceeds the cap.
    pub fn delay(&self, attempt: u32, jitter: f64) -> Duration {
        let cap = self.cap_for_attempt(attempt);
        scale_duration(cap, jitter.clamp(0.0, 1.0))
    }

    /// Whether another attempt is allowed after `attempts_made` attempts
    /// have already been made.
    pub fn allows(&self, attempts_made: u32) -> bool {
        attempts_made < self.max_attempts
    }

    /// Like [`Self::delay`], but at least a server-provided `Retry-After`
    /// hint when present, and never past `max_delay`.
    pub fn delay_with_hint(
        &self,
        attempt: u32,
        jitter: f64,
        retry_after: Option<Duration>,
    ) -> Duration {
        let delay = self.delay(attempt, jitter);
        match retry_after {
            Some(hint) => delay.max(hint).min(self.max_delay),
            None => delay,
        }
    }
}

/// Scale a duration by a fraction in `[0, 1]`. Durations too large for
/// an `f64` round trip come back unscaled rather than panicking.
fn scale_duration(duration: Duration, fraction: f64) -> Duration {
    if fraction == 1.0 {
        return duration;
    }
    Duration::try_from_secs_f64(duration.as_secs_f64() * fraction)
        .map_or(duration, |scaled| scaled.min(duration))
}

/// Parse a `Retry-After`-family header into a [`Duration`].
///
/// Supports `retry-after-ms` (an integer number of milliseconds, as pi's
/// providers send it) and `retry-after` as either an integer number of
/// seconds or an [HTTP-date](https://www.rfc-editor.org/rfc/rfc9110.html#section-10.2.3).
/// A valid decimal beyond the duration range saturates. Ignoring it
/// could turn a very long minimum wait into an immediate retry.
pub fn parse_retry_after(header_name: &str, value: &str) -> Option<Duration> {
    parse_retry_after_at(header_name, value, std::time::SystemTime::now())
}

fn parse_retry_after_at(
    header_name: &str,
    value: &str,
    now: std::time::SystemTime,
) -> Option<Duration> {
    let trimmed = value.trim();
    let ms = header_name.eq_ignore_ascii_case("retry-after-ms");
    if !ms && !header_name.eq_ignore_ascii_case("retry-after") {
        return None;
    }
    if !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        // Millisecond hints can exceed u64 while the number of whole
        // seconds still fits. Only decimal overflow can fail this parse.
        let units = trimmed.parse::<u128>().unwrap_or(u128::MAX);
        let seconds = if ms { units / 1_000 } else { units };
        let Ok(seconds) = u64::try_from(seconds) else {
            return Some(Duration::MAX);
        };
        let nanos = if ms {
            (units % 1_000) as u32 * 1_000_000
        } else {
            0
        };
        return Some(Duration::new(seconds, nanos));
    }
    if ms {
        return None;
    }
    let target = httpdate::parse_http_date(trimmed).ok()?;
    Some(target.duration_since(now).unwrap_or(Duration::ZERO))
}

#[cfg(test)]
mod jitter_tests {
    use super::*;

    /// Jitter samples are uniform-looking draws from `[0, 1)`: every one
    /// in range, and not all the same.
    #[test]
    fn jitter_samples_the_unit_interval() {
        let samples: Vec<f64> = (0..200).map(|_| jitter()).collect();
        assert!(
            samples.iter().all(|x| (0.0..1.0).contains(x)),
            "{samples:?}"
        );
        assert!(samples.iter().any(|x| *x != samples[0]));
        let mean = samples.iter().sum::<f64>() / samples.len() as f64;
        assert!((0.3..0.7).contains(&mean), "{mean}");
    }

    #[test]
    fn retry_after_parses_http_dates() {
        let now = std::time::UNIX_EPOCH + Duration::from_secs(1_760_000_000);
        let future = httpdate::fmt_http_date(now + Duration::from_secs(42));
        let past = httpdate::fmt_http_date(now - Duration::from_secs(10));
        assert_eq!(
            parse_retry_after_at("Retry-After", &future, now),
            Some(Duration::from_secs(42)),
        );
        assert_eq!(
            parse_retry_after_at("retry-after", &past, now),
            Some(Duration::ZERO),
        );
        assert_eq!(parse_retry_after_at("retry-after-ms", &future, now), None);
    }
}

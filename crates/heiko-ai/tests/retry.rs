//! Retry classification and backoff: see `docs/reference/agent-loop.md`
//! ("Retries") and `crates/heiko-ai/src/retry.rs`'s module doc for the
//! classification table this file tests exhaustively.

use std::time::Duration;

use hegel::{
    TestCase,
    generators::{self as gs, Generator as _},
};
use heiko_ai::{
    chatgpt::ApiError,
    refusal::Refusal,
    retry::{Class, Failure, classify},
};
use heiko_testing::generators;

/// A transport failure is retryable before the first event and fatal
/// after it: once the stream has started, resending would repeat what
/// went out, and the agent sees an `error` event instead (see the module
/// doc comment).
#[test]
fn transport_failures_retry_only_before_the_first_event() {
    let transport = |before_first_event| {
        classify(&Failure::Transport { before_first_event })
    };
    assert_eq!(transport(true), Class::Retryable);
    assert_eq!(transport(false), Class::Fatal);
}

/// Full jitter, against a reference in integer nanoseconds: the delay is
/// `jitter × min(max_delay, base × 2^(attempt−1))`, to within the
/// rounding of one `f64` multiplication, for any attempt up to
/// `u32::MAX` and any jitter in `[0, 1]`. So the delay never passes the
/// cap, and the cap (at jitter 1) never shrinks as attempts grow.
#[hegel::test(test_cases = 500)]
fn delay_matches_full_jitter_reference(tc: TestCase) {
    let policy = tc.draw(generators::retry_policy());
    let attempt = tc.draw(hegel::one_of!(
        gs::integers::<u32>().min_value(1).max_value(80),
        gs::integers::<u32>().min_value(1),
        gs::sampled_from(vec![64, 65, 66, 257, 65_537, u32::MAX - 1, u32::MAX]),
    ));
    let jitter = tc.draw(hegel::one_of!(
        gs::floats::<f64>().min_value(0.0).max_value(1.0),
        gs::sampled_from(vec![0.0, 1.0]),
    ));
    let base = policy.base.as_nanos();
    // 200 doublings outgrow any `max_delay`; past them the cap is flat.
    let cap = (0..(attempt - 1).min(200))
        .fold(base, |d, _| d.saturating_mul(2).min(u128::MAX / 4))
        .min(policy.max_delay.as_nanos());
    let expected = cap as f64 * jitter;
    let got = policy.delay(attempt, jitter).as_nanos() as f64;
    tc.note(&format!("cap = {cap} ns, expected = {expected} ns"));
    assert!((got - expected).abs() <= 1_000.0, "{got} vs {expected}");
}

/// A server-provided `Retry-After` hint is the least the backoff waits,
/// and `max_delay` the most: the wait is never under the backoff's own
/// delay or under the hint (as far as `max_delay` lets it go), never
/// over `max_delay`, and never over the larger of the two, so a hint
/// below the backoff changes nothing. The hint is drawn on either side
/// of the delay and of `max_delay`, and at each.
#[hegel::test(test_cases = 500)]
fn a_hint_bounds_the_backoff_from_below(tc: TestCase) {
    let policy = tc.draw(generators::retry_policy());
    let attempt = tc.draw(gs::integers::<u32>().min_value(1).max_value(40));
    let jitter = tc.draw(hegel::one_of!(
        gs::floats::<f64>().min_value(0.0).max_value(1.0),
        gs::sampled_from(vec![0.0, 1.0]),
    ));
    let delay = policy.delay(attempt, jitter);
    let ms = |d: Duration| u64::try_from(d.as_millis()).unwrap();
    let around = |at: Duration| {
        gs::integers::<i64>()
            .min_value(-2)
            .max_value(2)
            .map(move |step| ms(at).saturating_add_signed(step))
    };
    let hint = Duration::from_millis(tc.draw(hegel::one_of!(
        gs::integers::<u64>().max_value(30_000),
        around(delay),
        around(policy.max_delay),
    )));

    let wait = policy.delay_with_hint(attempt, jitter, Some(hint));

    assert!(wait <= policy.max_delay, "{wait:?}");
    assert!(wait >= delay, "{wait:?} under the backoff's {delay:?}");
    assert!(
        wait >= hint.min(policy.max_delay),
        "{wait:?} under {hint:?}"
    );
    assert!(
        wait <= hint.max(delay),
        "{wait:?} over {hint:?} and {delay:?}"
    );
    assert_eq!(policy.delay_with_hint(attempt, jitter, None), delay);
}

/// A `code` or `kind`: a name `classify` knows (as either field), or
/// arbitrary text.
#[hegel::composite]
fn error_name(tc: &TestCase) -> String {
    let known: Vec<String> = [
        "subscription_sharing_user_not_eligible",
        "subscription_sharing_usage_limit_exceeded",
        "subscription_sharing_usage_unavailable",
        "subscription_sharing_unsupported_capability",
        "subscription_sharing_route_not_supported",
        "subscription_sharing_invalid_user",
        "chatpass_v2_scope_not_authorized",
        "chatpass_v2_invalid_authorization_context",
        "subscription_sharing_user_unavailable",
        "rate_limit_exceeded",
        "server_error",
        "context_length_exceeded",
        "insufficient_quota",
        "billing_not_active",
        "billing_hard_limit_reached",
        "account_deactivated",
        "invalid_api_key",
        "api_error",
        "invalid_request_error",
    ]
    .iter()
    .map(|name| (*name).to_owned())
    .collect();
    tc.draw(hegel::one_of!(gs::sampled_from(known), generators::text(8)))
}

/// An HTTP error body that carries `code` and `type` (`kind`) as an
/// OpenAI error object does, each left out when `None`.
fn error_body(code: Option<&str>, kind: Option<&str>) -> String {
    let mut error = serde_json::Map::new();
    if let Some(code) = code {
        error.insert("code".into(), code.into());
    }
    if let Some(kind) = kind {
        error.insert("type".into(), kind.into());
    }
    serde_json::json!({ "error": error }).to_string()
}

/// The two readings of one refused request agree: the refusal a WebSocket
/// upgrade's HTTP error becomes is retried, overflows or stops the run
/// exactly as `classify` says for its `code`, `type` and status. Statuses
/// lean on the ones the table names, and on 409 and 401 and 403, which
/// the sign-in also reads.
///
/// Pinned: a 409 with nothing else, which the refusal used to retry and
/// `classify` stops on, and a 429 with `insufficient_quota`, which the
/// refusal used to retry for ever.
#[hegel::test(test_cases = 500)]
#[hegel::explicit_test_case(
    code = None::<String>,
    kind = None::<String>,
    status = 409u16,
)]
#[hegel::explicit_test_case(
    code = Some("insufficient_quota".to_owned()),
    kind = None::<String>,
    status = 429u16,
)]
fn a_refusal_and_classify_agree_on_one_failure(tc: TestCase) {
    let code = tc.draw(gs::optional(error_name()));
    let kind = tc.draw(gs::optional(error_name()));
    let status = tc.draw(hegel::one_of!(
        gs::sampled_from(vec![400u16, 401, 403, 408, 409, 429, 500, 503]),
        gs::integers::<u16>().max_value(700),
    ));
    let body = error_body(code.as_deref(), kind.as_deref());
    let refusal =
        Refusal::from_api(&ApiError::new(status, None, body.as_bytes()));
    let failure = Failure::Api {
        code: code.as_deref(),
        kind: kind.as_deref(),
        status: Some(status),
    };
    assert_eq!(refusal.class(), classify(&failure), "{failure:?}");
}

/// The property's shrunk case, and the loop retry.rs warns of: a bare
/// 409 stops the run as any other 4xx does, and `insufficient_quota`
/// stops it at 429 too, read from an upgrade's refusal as from
/// `classify`.
#[test]
fn a_bare_409_and_a_spent_quota_are_not_retried_from_a_refusal() {
    let refusal = |status: u16, body: &str| {
        Refusal::from_api(&ApiError::new(status, None, body.as_bytes())).class()
    };
    assert_eq!(refusal(409, ""), Class::Fatal);
    assert_eq!(refusal(409, &error_body(None, None)), Class::Fatal);
    let quota = error_body(Some("insufficient_quota"), None);
    assert_eq!(refusal(429, &quota), Class::Fatal);
    let overflow = error_body(Some("context_length_exceeded"), None);
    assert_eq!(refusal(400, &overflow), Class::ContextOverflow);
}

#[test]
fn retry_after_never_turns_a_large_decimal_into_an_absent_hint() {
    use heiko_ai::retry::parse_retry_after;
    for header in ["Retry-After", "retry-after-ms"] {
        for value in ["", "+1", "-1", "1.5", "1s", "1, 2", "01 23"] {
            assert_eq!(parse_retry_after(header, value), None, "{value:?}");
        }
        assert_eq!(
            parse_retry_after(header, &"9".repeat(300)),
            Some(Duration::MAX)
        );
    }
    let huge = (u64::MAX as u128 + 1).to_string();
    assert_eq!(parse_retry_after("retry-after", &huge), Some(Duration::MAX));
    assert_eq!(
        parse_retry_after("RETRY-AFTER-MS", &huge),
        Some(Duration::new(18_446_744_073_709_551, 616_000_000))
    );
    assert_eq!(
        parse_retry_after("RETRY-AFTER", " 000123 "),
        Some(Duration::from_secs(123))
    );
}

#[test]
fn exponential_backoff_saturates_even_from_a_one_nanosecond_base() {
    let policy = heiko_ai::retry::RetryPolicy {
        base: Duration::from_nanos(1),
        max_delay: Duration::MAX,
        max_attempts: u32::MAX,
    };
    assert_eq!(policy.delay(u32::MAX, 1.), Duration::MAX);
    assert_eq!(policy.delay(u32::MAX, 0.), Duration::ZERO);
    let zero = heiko_ai::retry::RetryPolicy {
        base: Duration::ZERO,
        ..policy
    };
    assert_eq!(zero.delay(u32::MAX, 1.), Duration::ZERO);
}

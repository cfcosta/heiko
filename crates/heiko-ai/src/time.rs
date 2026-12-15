//! Times as RFC 3339 in UTC via `jiff`.

use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds since 1970, now.
pub fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// `seconds` since 1970 as RFC 3339 UTC, e.g. `2026-09-29T12:00:00Z`.
pub fn rfc3339(seconds: u64) -> String {
    let dt = utc_datetime(i64::try_from(seconds).unwrap_or(i64::MAX));
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        dt.year(),
        dt.month(),
        dt.day(),
        dt.hour(),
        dt.minute(),
        dt.second(),
    )
}

/// The proleptic Gregorian date `days` after 1970-01-01, as `YYYY-MM-DD`.
pub fn date(days: u64) -> String {
    let secs = i64::try_from(days)
        .ok()
        .and_then(|d| d.checked_mul(86_400))
        .unwrap_or(i64::MAX);
    let dt = utc_datetime(secs);
    format!("{:04}-{:02}-{:02}", dt.year(), dt.month(), dt.day())
}

fn utc_datetime(seconds: i64) -> jiff::civil::DateTime {
    let ts = jiff::Timestamp::from_second(seconds)
        .unwrap_or(jiff::Timestamp::UNIX_EPOCH);
    jiff::tz::Offset::UTC.to_datetime(ts)
}

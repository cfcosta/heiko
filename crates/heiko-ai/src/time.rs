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

#[cfg(test)]
mod tests {
    use super::*;

    /// [`rfc3339`]'s date agrees with counting the days off one year
    /// and one month at a time, and its time of day reads back as the
    /// seconds into that day, each part in range.
    #[hegel::test(test_cases = 500)]
    fn dates_match_counting_days(tc: hegel::TestCase) {
        use hegel::generators as gs;
        // Up to the year 2400 or so, past a century that is not a leap
        // year (2100) and one that is (2000).
        let days: u64 = tc.draw(gs::integers::<u64>().max_value(157_000));
        let into_day: u64 = tc.draw(hegel::one_of!(
            gs::integers::<u64>().max_value(86_399),
            gs::sampled_from(vec![0, 59, 60, 3_599, 3_600, 86_399]),
        ));
        let stamp = rfc3339(days * 86_400 + into_day);
        let (day, time) = stamp.split_once('T').expect("a date and a time");
        assert_eq!(day, date(days));
        let time = time.strip_suffix('Z').expect("UTC");
        let parts: Vec<u64> =
            time.split(':').map(|part| part.parse().unwrap()).collect();
        assert!(time.split(':').all(|part| part.len() == 2), "{stamp}");
        let [hours, minutes, seconds] = parts[..] else {
            panic!("{stamp}");
        };
        assert!(hours < 24 && minutes < 60 && seconds < 60, "{stamp}");
        assert_eq!(hours * 3600 + minutes * 60 + seconds, into_day);
        let leap = |year: u64| {
            (year.is_multiple_of(4) && !year.is_multiple_of(100))
                || year.is_multiple_of(400)
        };
        let (mut year, mut left) = (1970, days);
        while left >= if leap(year) { 366 } else { 365 } {
            left -= if leap(year) { 366 } else { 365 };
            year += 1;
        }
        let lengths = [
            31,
            if leap(year) { 29 } else { 28 },
            31,
            30,
            31,
            30,
            31,
            31,
            30,
            31,
            30,
            31,
        ];
        let mut month = 0;
        while left >= lengths[month] {
            left -= lengths[month];
            month += 1;
        }
        assert_eq!(
            date(days),
            format!("{year:04}-{:02}-{:02}", month + 1, left + 1)
        );
    }
}

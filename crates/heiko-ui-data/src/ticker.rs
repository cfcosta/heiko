//! A clock that counts: the time since a start, until it stops, or the
//! time left until something is due. What it counts from is the caller's
//! state; only the drawing reads the clock, through [`now`].

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::format::clock;

/// What a ticker counts, in milliseconds since 1970.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Count {
    /// The time since `since`, to `until` once it stops: `1:23`.
    Since { since: i64, until: Option<i64> },
    /// The time left until `at`: `in 5m`, then `now`.
    Due { at: i64 },
    /// The time since `at`, said as how long ago: `now`, then `4m ago`.
    Ago { at: i64 },
}

/// Now, in milliseconds since 1970.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

/// What a ticker from `since` reads at `at`, never below zero: `m:ss`
/// within an hour, then hours and minutes, then days.
pub fn reading(since: i64, at: i64) -> String {
    let gap = Duration::from_millis(at.saturating_sub(since).max(0) as u64);
    let secs = gap.as_secs();
    match secs {
        ..3600 => clock(gap),
        3600..86_400 => format!("{}h {:02}m", secs / 3600, secs % 3600 / 60),
        _ => format!("{}d", secs / 86_400),
    }
}

/// What a countdown to `at` reads at `now`: `now` within a minute, then
/// the minutes, hours or days left.
pub fn due(at: i64, now: i64) -> String {
    let gap = at.saturating_sub(now) / 1000;
    match gap {
        ..60 => "now".to_owned(),
        60..3600 => format!("in {}m", gap / 60),
        3600..86_400 => format!("in {}h", gap / 3600),
        _ => format!("in {}d", gap / 86_400),
    }
}

/// How long ago `at` was, at `now`: `now` within a minute, then the
/// minutes, hours or days since.
pub fn ago(at: i64, now: i64) -> String {
    let gap = now.saturating_sub(at) / 1000;
    match gap {
        ..60 => "now".to_owned(),
        60..3600 => format!("{}m ago", gap / 60),
        3600..86_400 => format!("{}h ago", gap / 3600),
        _ => format!("{}d ago", gap / 86_400),
    }
}

impl Count {
    /// What it reads at `now`, and whether it still changes.
    pub fn read(self, now: i64) -> (String, bool) {
        match self {
            Self::Since { since, until } => {
                (reading(since, until.unwrap_or(now)), until.is_none())
            }
            Self::Due { at } => (due(at, now), at > now),
            Self::Ago { at } => (ago(at, now), true),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ticker reads the minutes and seconds since its start, and none
    /// before it.
    #[test]
    fn it_reads_the_time_since_its_start() {
        assert_eq!(reading(1_000, 1_000), "0:00");
        assert_eq!(reading(1_000, 84_999), "1:23");
        assert_eq!(reading(5_000, 1_000), "0:00");
        assert_eq!(reading(0, 3_725_000), "1h 02m");
        assert_eq!(reading(0, 86_406_000), "1d");
    }

    /// A countdown reads the time left in its largest whole unit, and
    /// `now` within a minute or once past; only a running clock changes.
    #[test]
    fn a_countdown_reads_the_time_left() {
        let minute = 60_000;
        assert_eq!(due(30_000, 0), "now");
        assert_eq!(due(5 * minute, 0), "in 5m");
        assert_eq!(due(90 * minute, 0), "in 1h");
        assert_eq!(due(50 * 60 * minute, 0), "in 2d");
        assert_eq!(due(0, minute), "now");
        assert!(Count::Due { at: minute }.read(0).1);
        assert!(!Count::Due { at: 0 }.read(minute).1);
        assert!(
            !Count::Since {
                since: 0,
                until: Some(1)
            }
            .read(5)
            .1
        );
    }

    /// A time ago reads `now` within a minute, then the largest whole
    /// unit since, and keeps counting.
    #[test]
    fn a_time_ago_reads_the_time_since() {
        let minute = 60_000;
        assert_eq!(ago(0, 59_999), "now");
        assert_eq!(ago(5_000, 0), "now");
        assert_eq!(ago(0, 4 * minute + 30_000), "4m ago");
        assert_eq!(ago(0, 125 * minute), "2h ago");
        assert_eq!(ago(0, 3 * 24 * 60 * minute), "3d ago");
        assert!(Count::Ago { at: 0 }.read(minute).1);
    }

    /// A time in milliseconds: anywhere, or near a unit's edge, or at
    /// the ends of the range, where a gap saturates.
    fn time() -> impl hegel::PrintableGenerator<i64> {
        use hegel::generators::{self as gs, Generator as _};
        hegel::one_of!(
            gs::integers::<i64>(),
            gs::tuples!(
                gs::sampled_from(vec![
                    0i64,
                    60_000,
                    3_600_000,
                    86_400_000,
                    172_800_000,
                ]),
                gs::integers::<i64>().min_value(-1_500).max_value(1_500),
            )
            .map(|(edge, off)| edge + off),
            gs::sampled_from(vec![
                i64::MIN,
                i64::MIN + 1,
                i64::MAX - 1,
                i64::MAX,
            ]),
        )
    }

    /// The seconds a reading says, the least it can stand for.
    fn seconds(text: &str) -> i64 {
        let number = |text: &str| text.parse::<i64>().unwrap();
        if let Some(days) = text.strip_suffix('d') {
            number(days) * 86_400
        } else if let Some((hours, minutes)) = text.split_once("h ") {
            let minutes = minutes.strip_suffix('m').unwrap();
            number(hours) * 3600 + number(minutes) * 60
        } else {
            let (minutes, secs) = text.split_once(':').unwrap();
            number(minutes) * 60 + number(secs)
        }
    }

    /// The seconds a countdown or an "ago" says, `now` as none.
    fn gap(text: &str) -> i64 {
        let number =
            |text: &str, unit: i64| text.parse::<i64>().unwrap() * unit;
        match text.split_at(text.len() - 1) {
            _ if text == "now" => 0,
            (n, "m") => number(n, 60),
            (n, "h") => number(n, 3600),
            (n, "d") => number(n, 86_400),
            _ => panic!("{text:?} is no gap"),
        }
    }

    /// Countdown and "ago" mirror each other and are monotone: a
    /// countdown to `a` at `n` says what "ago" says of `n` at `a`, its
    /// `in ` for the other's ` ago`; and as time goes on a ticker's
    /// reading and an "ago" never go down, a countdown never up.
    #[hegel::test(test_cases = 1000)]
    fn countdown_and_ago_mirror_each_other_and_are_monotone(
        tc: hegel::TestCase,
    ) {
        let (a, n) = (tc.draw(time()), tc.draw(time()));
        let (due, ago) = (due(a, n), ago(n, a));
        let due = due.strip_prefix("in ").unwrap_or(&due);
        let ago = ago.strip_suffix(" ago").unwrap_or(&ago);
        assert_eq!(due, ago, "{a} and {n}");

        let since = tc.draw(time());
        let (early, late) = (a.min(n), a.max(n));
        assert!(
            seconds(&reading(since, early)) <= seconds(&reading(since, late)),
            "from {since}: {early} then {late}"
        );
        let strip = |text: String| {
            let text = text.strip_suffix(" ago").unwrap_or(&text);
            gap(text.strip_prefix("in ").unwrap_or(text))
        };
        let (ago, due) = (super::ago, super::due);
        assert!(strip(ago(since, early)) <= strip(ago(since, late)));
        assert!(strip(due(since, early)) >= strip(due(since, late)));
    }
}

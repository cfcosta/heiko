//! The same recurrence drives declared triggers and agent-created timers.
//! Parse the textual forms only on entry from Luau or persistent storage.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};

use crate::TimeOfDay;

/// A day of the week as schedules write it (`Mon` to `Sun`).
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
)]
pub enum Weekday {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl Weekday {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Mon => "Mon",
            Self::Tue => "Tue",
            Self::Wed => "Wed",
            Self::Thu => "Thu",
            Self::Fri => "Fri",
            Self::Sat => "Sat",
            Self::Sun => "Sun",
        }
    }
}

const YEAR: i64 = 366 * 86_400;

/// An interval long enough to be used by an autonomous trigger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Interval(i64);

impl Interval {
    pub const MAX_SECONDS: i64 = YEAR;
    pub fn seconds(self) -> i64 {
        self.0
    }
}

impl FromStr for Interval {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match crate::duration(text) {
            None => Err(format!("`{text}` is not a duration, like \"15m\"")),
            Some(n) if n < 60 => Err(format!(
                "`{text}` is shorter than a minute, the shortest a schedule may be"
            )),
            Some(n) if n > YEAR => Err("A year ahead is the furthest".into()),
            Some(n) => Ok(Self(n)),
        }
    }
}

impl Serialize for Interval {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        display(self, s)
    }
}

impl<'de> Deserialize<'de> for Interval {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        parse(d)
    }
}

impl fmt::Display for Interval {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (seconds, unit) in [(86400, "d"), (3600, "h"), (60, "m")] {
            if self.0 % seconds == 0 {
                return write!(f, "{}{unit}", self.0 / seconds);
            }
        }
        write!(f, "{}s", self.0)
    }
}

fn parse<'de, T: FromStr<Err = String>, D: Deserializer<'de>>(
    d: D,
) -> Result<T, D::Error> {
    String::deserialize(d)?.parse().map_err(D::Error::custom)
}

fn display<S: Serializer>(
    value: &impl fmt::Display,
    s: S,
) -> Result<S::Ok, S::Error> {
    s.collect_str(value)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cadence", rename_all = "snake_case", deny_unknown_fields)]
pub enum ScheduleCadence {
    Every {
        every: Interval,
    },
    DailyAt {
        #[serde(deserialize_with = "parse", serialize_with = "display")]
        at: TimeOfDay,
        #[serde(default)]
        days: Vec<Weekday>,
    },
}

impl ScheduleCadence {
    /// Advance from the scheduled instant, coalescing missed occurrences.
    /// A calendar or arithmetic failure leaves the timer eligible for retry.
    pub fn next(
        &self,
        clock: &dyn crate::Clock,
        anchor: i64,
        now: i64,
    ) -> Result<i64, &'static str> {
        let next = match self {
            Self::Every {
                every: Interval(seconds),
            } => {
                let elapsed = (i128::from(now) - i128::from(anchor))
                    .rem_euclid(i128::from(*seconds));
                now.checked_add(*seconds - elapsed as i64)
            }
            Self::DailyAt { at, days } => at.next_after(clock, now, |day| {
                days.is_empty() || days.iter().any(|d| *d as usize == day)
            }),
        };
        next.ok_or("No next occurrence is representable")
    }

    pub fn label(&self) -> String {
        match self {
            Self::Every { every } => format!("every {every}"),
            Self::DailyAt { at, days } if days.is_empty() => at.to_string(),
            Self::DailyAt { at, days } => format!(
                "{at} {}",
                days.iter()
                    .map(Weekday::as_str)
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use hegel::generators as gs;

    use super::*;
    use crate::FakeClock;

    #[hegel::test(test_cases = 180)]
    fn an_interval_keeps_its_anchor_across_missed_ticks(tc: hegel::TestCase) {
        let period =
            tc.draw(gs::integers::<i64>().min_value(60).max_value(YEAR));
        let missed =
            tc.draw(gs::integers::<i64>().min_value(0).max_value(10000));
        let late =
            tc.draw(gs::integers::<i64>().min_value(0).max_value(period - 1));
        let anchor = -123;
        let now = anchor + period * missed + late;
        let c = ScheduleCadence::Every {
            every: Interval(period),
        };
        let roundtrip: ScheduleCadence =
            serde_json::from_value(serde_json::to_value(&c).unwrap()).unwrap();
        assert_eq!(
            roundtrip.next(&FakeClock::new(now, 0), anchor, now),
            Ok(anchor + (missed + 1) * period)
        );
    }

    #[hegel::test(test_cases = 120)]
    fn calendar_fires_on_the_next_selected_weekday(tc: hegel::TestCase) {
        let day = tc.draw(gs::integers::<usize>().max_value(6));
        let now = tc.draw(
            gs::integers::<i64>()
                .min_value(-10000000)
                .max_value(10000000),
        );
        let offset =
            tc.draw(gs::integers::<i32>().min_value(-12).max_value(14)) * 3600;
        let clock = FakeClock::new(now, offset);
        let c = ScheduleCadence::DailyAt {
            at: "09:17".parse().unwrap(),
            days: vec![
                [
                    Weekday::Mon,
                    Weekday::Tue,
                    Weekday::Wed,
                    Weekday::Thu,
                    Weekday::Fri,
                    Weekday::Sat,
                    Weekday::Sun,
                ][day],
            ],
        };
        let due = c.next(&clock, now, now).unwrap();
        assert_eq!(crate::weekday(&clock, due), day);
        assert!(crate::local(&clock, due).ends_with("09:17"));
        assert!(due > now && due <= now + 7 * 86400);
    }

    #[test]
    fn a_recurring_timer_cannot_signal_completion_on_overflow() {
        let c = ScheduleCadence::Every {
            every: "1h".parse().unwrap(),
        };
        assert!(c.next(&FakeClock::new(i64::MAX, 0), 0, i64::MAX).is_err());
    }
}

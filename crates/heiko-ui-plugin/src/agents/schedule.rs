//! A requested schedule is parsed at the tool boundary and installed against the host clock.

use heiko_clock::{Clock, Interval, LocalMinute, ScheduleCadence, Weekday};
use serde::{Deserialize, Serialize};

use super::{MessageText, ScheduleId};

/// What a due timer does. A notification never creates a model turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimerAction {
    Wake,
    Notify,
}

/// A timer cannot shadow the Inbox trigger. Active program names are
/// checked separately under the publishing lock.
#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(try_from = "String")]
pub struct TimerName(String);

impl TimerName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::borrow::Borrow<str> for TimerName {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl TryFrom<String> for TimerName {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        let name = value.trim();
        if name == "ask" {
            return Err("The Inbox already uses ask");
        }
        if name.len() <= 40
            && name.starts_with(|c: char| c.is_ascii_lowercase())
            && name.bytes().all(|c| {
                c.is_ascii_lowercase()
                    || c.is_ascii_digit()
                    || matches!(c, b'-' | b'_')
            })
        {
            Ok(Self(name.to_owned()))
        } else {
            Err(
                "A timer name starts with a letter and uses up to 40 lowercase letters, digits, dashes or underscores",
            )
        }
    }
}

/// Named projection for the agent and its UI. Only the map owns a timer's name on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scheduled {
    pub name: TimerName,
    #[serde(flatten)]
    pub timer: Timer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timer {
    pub id: ScheduleId,
    pub note: MessageText,
    pub when: When,
    pub action: TimerAction,
    /// Next occurrence as epoch seconds.
    pub next: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum When {
    Once,
    Repeat(ScheduleCadence),
}

impl When {
    /// How often, in a few words: `once`, `every 15m`, `09:00 Mon Fri`.
    pub fn label(&self) -> String {
        match self {
            When::Once => "once".to_owned(),
            When::Repeat(cadence) => cadence.label(),
        }
    }
}

/// Only a parsed plan can be installed. The time zone and current date
/// are resolved at installation, once, against the host's clock.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "PlanWire")]
pub struct Plan {
    name: TimerName,
    note: MessageText,
    when: PlanWhen,
    action: TimerAction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PlanWhen {
    In(Interval),
    On(LocalMinute),
    Repeat(ScheduleCadence),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanWire {
    name: TimerName,
    note: MessageText,
    action: TimerAction,
    #[serde(rename = "in")]
    after: Option<String>,
    on: Option<String>,
    every: Option<String>,
    at: Option<String>,
    days: Option<Vec<Weekday>>,
}

impl TryFrom<PlanWire> for Plan {
    type Error = String;

    fn try_from(wire: PlanWire) -> Result<Self, Self::Error> {
        let when = match (wire.after, wire.on, wire.every, wire.at, wire.days) {
            (Some(after), None, None, None, None) => {
                PlanWhen::In(after.parse()?)
            }
            (None, Some(on), None, None, None) => PlanWhen::On(on.parse()?),
            (None, None, Some(every), None, None) => {
                PlanWhen::Repeat(ScheduleCadence::Every {
                    every: every.parse()?,
                })
            }
            (None, None, None, Some(at), days) => {
                PlanWhen::Repeat(ScheduleCadence::DailyAt {
                    at: at.parse()?,
                    days: days.unwrap_or_default(),
                })
            }
            (_, _, _, None, Some(_)) => {
                return Err("Choose weekdays only with `at`".into());
            }
            _ => {
                return Err(
                    "Say when with one of `in`, `on`, `every` or `at`".into()
                );
            }
        };
        Ok(Self {
            name: wire.name,
            note: wire.note,
            action: wire.action,
            when,
        })
    }
}

impl Plan {
    pub fn name(&self) -> &str {
        self.name.as_str()
    }

    /// Resolve relative and local times only once the host can install the timer.
    pub fn resolve(self, clock: &dyn Clock) -> Result<Scheduled, String> {
        let (when, next) = self.when.resolve(clock, clock.now())?;
        Ok(Scheduled {
            name: self.name,
            timer: Timer {
                id: ScheduleId::allocate(),
                note: self.note,
                action: self.action,
                when,
                next,
            },
        })
    }
}

impl PlanWhen {
    fn resolve(
        self,
        clock: &dyn Clock,
        now: i64,
    ) -> Result<(When, i64), String> {
        let at = match self {
            Self::In(delay) => now
                .checked_add(delay.seconds())
                .ok_or("A year ahead is the furthest")?,
            Self::On(date) => date
                .resolve(clock)
                .ok_or("That minute is skipped by the local clock")?,
            Self::Repeat(cadence) => {
                let next = cadence.next(clock, now, now)?;
                return Ok((When::Repeat(cadence), next));
            }
        };
        match at.saturating_sub(now) {
            ..60 => {
                Err("Pick a later time: a minute from now is the soonest"
                    .into())
            }
            60..=Interval::MAX_SECONDS => Ok((When::Once, at)),
            _ => Err("A year ahead is the furthest".into()),
        }
    }
}

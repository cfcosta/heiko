//! A requested schedule is parsed at the tool boundary and installed against the host clock.

use heiko_clock::{Clock, Interval, LocalMinute, ScheduleCadence, Weekday};
use serde::{Deserialize, Serialize};

use super::{MessageText, ScheduleId};

/// What a due timer does. A notification never creates a model turn.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum TimerAction {
    #[default]
    Wake,
    Notify,
}

/// Persisted timer, also used by the local UI and the plugin bridge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scheduled {
    pub id: ScheduleId,
    pub name: String,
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
    name: String,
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
    name: String,
    note: MessageText,
    #[serde(default)]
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
        let name = wire.name.trim();
        let valid = (1..=40).contains(&name.len())
            && name.starts_with(|c: char| c.is_ascii_lowercase())
            && name.chars().all(|c| {
                c.is_ascii_lowercase()
                    || c.is_ascii_digit()
                    || c == '-'
                    || c == '_'
            });
        if !valid {
            return Err(format!(
                "`{name}` cannot name a schedule: lower-case letters, digits, \
                 `-` and `_`, starting with a letter, at most 40"
            ));
        }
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
            name: name.to_owned(),
            note: wire.note,
            action: wire.action,
            when,
        })
    }
}

impl Plan {
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Resolve relative and local times only once the host can install the timer.
    pub fn resolve(self, clock: &dyn Clock) -> Result<Scheduled, String> {
        let (when, next) = self.when.resolve(clock, clock.now())?;
        Ok(Scheduled {
            id: ScheduleId::allocate(),
            name: self.name,
            note: self.note,
            action: self.action,
            when,
            next,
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

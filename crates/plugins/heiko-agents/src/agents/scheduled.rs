//! Declared and agent-created schedules share the same local clock and cadence.

use serde::Deserialize;
use serde_json::json;

use super::Agents;
use crate::{
    NAME,
    ScheduleCadence,
    Scheduled,
    TimerAction,
    TriggerKind,
    Weekday,
    When,
    clock,
    event::{Event, Kind},
    registry::Read,
    state::Due,
};

/// The most an agent may have scheduled at once: one that schedules in
/// a loop stops here, not at its cap.
pub const MAX_SCHEDULED: usize = 100;

/// Only a parsed plan can be installed. The time zone and current date
/// are resolved at installation, once, against the host's clock.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "PlanWire")]
pub struct Plan {
    name: String,
    note: String,
    when: PlanWhen,
    action: TimerAction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PlanWhen {
    In(crate::Interval),
    On(clock::LocalMinute),
    Repeat(ScheduleCadence),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanWire {
    name: String,
    note: String,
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
        let note = wire.note.trim();
        if note.is_empty() {
            return Err("Leave a note for the scheduled time".into());
        }
        if note.chars().count() > crate::MAX_TEXT {
            return Err(format!(
                "Keep the note under {} characters",
                crate::MAX_TEXT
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
            note: note.to_owned(),
            action: wire.action,
            when,
        })
    }
}

impl PlanWhen {
    fn resolve(
        self,
        clock: &dyn clock::Clock,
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
            60..=crate::Interval::MAX_SECONDS => Ok((When::Once, at)),
            _ => Err("A year ahead is the furthest".into()),
        }
    }
}

/// What [`Agents::schedule`] made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    pub scheduled: Scheduled,
    /// It took the place of one of the same name.
    pub replaced: bool,
}

impl Agents {
    /// Schedules `plan` for `agent`, in place of one of the same name.
    /// Why not, in words for the agent.
    pub async fn schedule(
        &self,
        agent: &str,
        plan: Plan,
    ) -> Result<Made, String> {
        // An inactive policy must not admit new autonomous work.
        self.policy()?;
        let Plan {
            name,
            note,
            when,
            action,
        } = plan;
        if name == "ask"
            || self.0.registry.live(agent).await.is_some_and(|live| {
                live.declared
                    .triggers
                    .iter()
                    .any(|known| known.name == name)
            })
        {
            return Err(format!(
                "`{name}` is a trigger of yours already: name it otherwise"
            ));
        }
        let clock = self.0.clock.as_ref();
        let now = clock.now();
        let (when, next) = when.resolve(clock, now)?;
        let scheduled = Scheduled {
            name: name.clone(),
            note,
            when,
            next,
            action,
        };
        let made = self
            .0
            .store
            .transact(agent, |kept| {
                if kept.scheduled.len() >= MAX_SCHEDULED
                    && !kept.scheduled.contains_key(&name)
                {
                    return Err(anyhow::anyhow!(
                        "You have {MAX_SCHEDULED} scheduled. Cancel some first"
                    ));
                }
                let replaced =
                    kept.scheduled.insert(name, scheduled.clone()).is_some();
                Ok(Made {
                    scheduled,
                    replaced,
                })
            })
            .await
            .map_err(|e| format!("{e:#}"))?;
        self.0.env.refresh();
        Ok(made)
    }

    /// Cancels what `agent` scheduled as `name`: whether there was one.
    pub async fn unschedule(
        &self,
        agent: &str,
        name: &str,
    ) -> anyhow::Result<bool> {
        let gone = self
            .0
            .store
            .update(agent, |kept| kept.scheduled.remove(name.trim()))
            .await?
            .is_some();
        if gone {
            self.0.env.refresh();
        }
        Ok(gone)
    }

    /// What `agent` has scheduled, soonest first.
    pub async fn scheduled(
        &self,
        agent: &str,
    ) -> anyhow::Result<Vec<Scheduled>> {
        let mut scheduled: Vec<Scheduled> = self
            .0
            .store
            .read(agent, |kept| kept.scheduled.values().cloned().collect())
            .await?;
        scheduled.sort_by(|a, b| (a.next, &a.name).cmp(&(b.next, &b.name)));
        Ok(scheduled)
    }

    /// What time it is, by the agents' clock.
    pub fn now(&self) -> i64 {
        self.0.clock.now()
    }

    /// `at` as the host's local date and time, as the agent reads and
    /// writes its schedules' times.
    pub fn local_time(&self, at: i64) -> String {
        clock::local(self.0.clock.as_ref(), at)
    }

    /// Commit the next occurrence and its effect together. No suspension
    /// between checking the deadline and consuming a timer.
    pub(super) async fn fire_schedules(
        &self,
        agent: &str,
        read: &Read,
        now: i64,
    ) -> anyhow::Result<bool> {
        let clock = self.0.clock.as_ref();
        let declared: std::collections::BTreeMap<_, _> = read
            .live
            .iter()
            .flat_map(|live| &live.declared.triggers)
            .filter_map(|trigger| match &trigger.kind {
                TriggerKind::Schedule(cadence) => {
                    Some((trigger.name.as_str(), cadence))
                }
                _ => None,
            })
            .collect();

        self.0
            .store
            .transact(agent, |kept| kept.fire_due(agent, clock, now, declared))
            .await
    }
}

impl crate::state::Kept {
    fn fire_due(
        &mut self,
        agent: &str,
        clock: &dyn clock::Clock,
        now: i64,
        declared: std::collections::BTreeMap<&str, &ScheduleCadence>,
    ) -> anyhow::Result<bool> {
        let before = self.schedules.len();
        self.schedules.retain(|name, due| {
            declared
                .get(name.as_str())
                .is_some_and(|&c| c == &due.cadence)
        });
        let mut changed = self.schedules.len() != before;
        let mut events = Vec::new();
        for (name, cadence) in declared {
            let Some(timer) = self.schedules.get_mut(name) else {
                match cadence.next(clock, now, now) {
                    Ok(next) => {
                        self.schedules.insert(
                            name.to_owned(),
                            Due {
                                cadence: cadence.clone(),
                                next,
                            },
                        );
                        changed = true;
                    }
                    Err(e) => eprintln!("{NAME}: {agent}: {name}: {e}"),
                }
                continue;
            };
            let due = timer.next;
            if due > now {
                continue;
            }
            match cadence.next(clock, due, now) {
                Ok(next) => {
                    timer.next = next;
                    events.push(Event {
                        trigger: name.to_owned(),
                        kind: Kind::Schedule,
                        id: format!("{name}:{due}"),
                        at: now,
                        data: json!({"due":due}),
                    });
                }
                Err(e) => eprintln!("{NAME}: {agent}: {name}: {e}"),
            }
        }
        let mut notes = Vec::new();
        self.scheduled.retain(|name, timer| {
            let due = timer.next;
            if due > now || (self.paused && timer.action == TimerAction::Notify)
            {
                return true;
            }
            let repeats = match &timer.when {
                When::Once => false,
                When::Repeat(cadence) => match cadence.next(clock, due, now) {
                    Ok(next) => {
                        timer.next = next;
                        true
                    }
                    Err(e) => {
                        eprintln!("{NAME}: {agent}: {name}: {e}");
                        return true;
                    }
                },
            };
            match timer.action {
                TimerAction::Notify => notes.push(timer.note.clone()),
                TimerAction::Wake => events.push(Event {
                    trigger: name.clone(),
                    kind: Kind::Scheduled,
                    id: format!("{name}:{due}"),
                    at: now,
                    data: json!({
                    "note": timer.note,
                    "due": due,
                    "repeats": repeats,
                    }),
                }),
            }
            repeats
        });
        changed |= !events.is_empty() || !notes.is_empty();
        for event in events {
            self.enqueue(event);
        }
        for note in notes {
            self.leave(now, &note, None)?;
        }
        Ok(changed)
    }
}

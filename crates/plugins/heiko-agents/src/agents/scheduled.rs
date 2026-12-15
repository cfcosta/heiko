//! What an agent schedules for itself from its conversation (ADR 0037,
//! ADR 0070): once, or again and again, kept in heiko's state beside its
//! queue rather than in its `src/agent.luau`. Validation and next-due
//! calculation are delegated to `heiko.agent-policy`.

use heiko_ui_plugin::agent_policy::{PlanInput, ValidatedWhen};
use serde::Deserialize;
use serde_json::json;

use super::{Agents, local_week};
use crate::{
    NAME,
    Scheduled,
    Weekday,
    When,
    clock,
    event::{Event, Kind},
};

/// The most an agent may have scheduled at once: one that schedules in
/// a loop stops here, not at its cap.
pub const MAX_SCHEDULED: usize = 100;

/// A validated schedule name: lower-case ASCII letters, digits, `-` and `_`,
/// starting with a letter, at most 40 bytes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ScheduleName(String);

impl ScheduleName {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let name = raw.trim();
        let valid = (1..=40).contains(&name.len())
            && name.starts_with(|c: char| c.is_ascii_lowercase())
            && name.chars().all(|c| {
                c.is_ascii_lowercase()
                    || c.is_ascii_digit()
                    || c == '-'
                    || c == '_'
            });
        if valid {
            Ok(Self(name.to_owned()))
        } else {
            Err(format!(
                "`{name}` cannot name a schedule: lower-case letters, digits, \
                 `-` and `_`, starting with a letter, at most 40"
            ))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

/// A trimmed, non-empty string (such as a schedule's note).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NonEmptyTrimmedString(String);

impl NonEmptyTrimmedString {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            Err("Leave yourself a note: what to do then".to_owned())
        } else {
            Ok(Self(trimmed.to_owned()))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

/// When a [`Plan`] asks to fire: once (`In` or `On`) or again and again
/// (`Every` or `At`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanWhen {
    /// Once, after this long: `"2h"`.
    In(String),
    /// Once, at this local date and time: `"2026-10-13 09:00"`.
    On(String),
    /// Every interval: `"15m"`.
    Every(String),
    /// At a local time each day (`"09:00"`), on `days` (empty is every day).
    At { at: String, days: Vec<Weekday> },
}

/// What an agent asks to schedule: a validated name, a non-empty note, and
/// exactly one of `in`, `on`, `every`, or `at`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "PlanWire")]
pub struct Plan {
    pub name: ScheduleName,
    pub note: NonEmptyTrimmedString,
    pub when: PlanWhen,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanWire {
    name: String,
    note: String,
    #[serde(default, rename = "in")]
    after: Option<String>,
    #[serde(default)]
    on: Option<String>,
    #[serde(default)]
    every: Option<String>,
    #[serde(default)]
    at: Option<String>,
    #[serde(default)]
    days: Vec<String>,
}

impl TryFrom<PlanWire> for Plan {
    type Error = String;

    fn try_from(wire: PlanWire) -> Result<Self, Self::Error> {
        let name = ScheduleName::parse(&wire.name)?;
        let note = NonEmptyTrimmedString::parse(&wire.note)?;
        let when = match (wire.after, wire.on, wire.every, wire.at) {
            (Some(after), None, None, None) => PlanWhen::In(after),
            (None, Some(on), None, None) => PlanWhen::On(on),
            (None, None, Some(every), None) => PlanWhen::Every(every),
            (None, None, None, Some(at)) => {
                let days = wire
                    .days
                    .iter()
                    .map(|day| Weekday::parse(day))
                    .collect::<Result<Vec<_>, _>>()?;
                PlanWhen::At { at, days }
            }
            _ => {
                return Err(
                    "Say when with one of `in` or `on`, for once, or `every` \
                     or `at`, for again and again"
                        .to_owned(),
                );
            }
        };
        Ok(Self { name, note, when })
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
        let policy = self.policy()?;
        let now = self.0.clock.now();
        let clock = self.0.clock.as_ref();
        let declared_triggers: Vec<String> = self
            .0
            .registry
            .live(agent)
            .await
            .map(|live| {
                live.declared
                    .triggers
                    .iter()
                    .map(|known| known.name.clone())
                    .collect()
            })
            .unwrap_or_default();
        let (current_count, replacing) = self
            .read_kept(agent, |kept| {
                (
                    kept.scheduled.len(),
                    kept.scheduled.contains_key(plan.name.as_str()),
                )
            })
            .await;
        let (after, on, every, at, days) = match plan.when {
            PlanWhen::In(after) => (Some(after), None, None, None, Vec::new()),
            PlanWhen::On(on) => (None, Some(on), None, None, Vec::new()),
            PlanWhen::Every(every) => {
                (None, None, Some(every), None, Vec::new())
            }
            PlanWhen::At { at, days } => (
                None,
                None,
                None,
                Some(at),
                days.into_iter().map(|d| d.as_str().to_owned()).collect(),
            ),
        };
        let on_parsed =
            on.as_deref().and_then(|on| clock::parse_local(clock, on));
        let on_local = on_parsed.map(|at| clock::local(clock, at));
        let on_example = clock::local(clock, now.saturating_add(86_400));
        let (day_midnights, day_weekdays) = local_week(clock, now);

        let validated = policy
            .validate_plan(PlanInput {
                name: plan.name.into_inner(),
                note: plan.note.into_inner(),
                after,
                on,
                on_parsed,
                on_local,
                on_example,
                every,
                at,
                days,
                now,
                declared_triggers,
                current_count,
                replacing,
                day_midnights,
                day_weekdays,
            })
            .await?;

        let when = match validated.when {
            ValidatedWhen::Once { at } => When::Once { at },
            ValidatedWhen::Every { every } => When::Every { every },
            ValidatedWhen::Daily { at, days } => When::Daily { at, days },
        };
        let scheduled = Scheduled {
            name: validated.name.clone(),
            note: validated.note,
            when,
            next: validated.next,
            last: None,
        };
        let made = self
            .with_kept(agent, |kept| {
                let replaced = kept.scheduled.contains_key(&validated.name);
                if !replaced && kept.scheduled.len() >= MAX_SCHEDULED {
                    return Err(format!(
                        "You have {MAX_SCHEDULED} scheduled, the most you may: \
                         cancel some first"
                    ));
                }
                kept.scheduled.insert(validated.name, scheduled.clone());
                Ok(Made {
                    scheduled,
                    replaced,
                })
            })
            .await?;
        self.0.env.refresh();
        Ok(made)
    }

    /// Cancels what `agent` scheduled as `name`: whether there was one.
    pub async fn unschedule(&self, agent: &str, name: &str) -> bool {
        let gone = self
            .with_kept(agent, |kept| kept.scheduled.remove(name.trim()))
            .await
            .is_some();
        if gone {
            self.0.env.refresh();
        }
        gone
    }

    /// What `agent` has scheduled, soonest first.
    pub async fn scheduled(&self, agent: &str) -> Vec<Scheduled> {
        let mut scheduled: Vec<Scheduled> = self
            .read_kept(agent, |kept| kept.scheduled.values().cloned().collect())
            .await;
        scheduled.sort_by(|a, b| (a.next, &a.name).cmp(&(b.next, &b.name)));
        scheduled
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

    /// Queues what `agent` scheduled that came due: one that fires once
    /// goes, one that repeats moves past now. Whether anything did.
    pub(super) async fn fire_scheduled(&self, agent: &str, now: i64) -> bool {
        let due: Vec<Scheduled> = self
            .read_kept(agent, |kept| {
                kept.scheduled
                    .values()
                    .filter(|scheduled| scheduled.next <= now)
                    .cloned()
                    .collect()
            })
            .await;
        if due.is_empty() {
            return false;
        }
        let policy = match self.policy() {
            Ok(policy) => policy,
            Err(error) => {
                eprintln!(
                    "{NAME}: {agent}: cannot evaluate scheduled plans: {error}"
                );
                return false;
            }
        };
        let (day_midnights, day_weekdays) =
            local_week(self.0.clock.as_ref(), now);
        let mut outcomes: Vec<(Scheduled, Option<i64>)> =
            Vec::with_capacity(due.len());
        for scheduled in due {
            let next_after = match &scheduled.when {
                When::Once { .. } => None,
                When::Every { every } => {
                    super::eval_next_due(
                        policy.as_ref(),
                        agent,
                        "scheduled",
                        &scheduled.name,
                        Some(every.clone()),
                        None,
                        Vec::new(),
                        now,
                        Some(scheduled.next),
                        &day_midnights,
                        &day_weekdays,
                    )
                    .await
                }
                When::Daily { at, days } => {
                    super::eval_next_due(
                        policy.as_ref(),
                        agent,
                        "scheduled",
                        &scheduled.name,
                        None,
                        Some(at.clone()),
                        days.clone(),
                        now,
                        Some(scheduled.next),
                        &day_midnights,
                        &day_weekdays,
                    )
                    .await
                }
            };
            outcomes.push((scheduled, next_after));
        }
        self.with_kept(agent, |kept| {
            let mut fired_any = false;
            for (scheduled, next_after) in outcomes {
                let still_due = kept
                    .scheduled
                    .get(&scheduled.name)
                    .is_some_and(|current| current.next == scheduled.next);
                if !still_due {
                    continue;
                }
                fired_any = true;
                let event = Event {
                    trigger: scheduled.name.clone(),
                    kind: Kind::Scheduled,
                    id: format!("{}:{}", scheduled.name, scheduled.next),
                    at: now,
                    data: json!({
                        "note": scheduled.note,
                        "due": scheduled.next,
                        "repeats": next_after.is_some(),
                    }),
                };
                let known = kept.queue.iter().any(|queued| {
                    queued.trigger == event.trigger && queued.id == event.id
                });
                if !known {
                    kept.fired.insert(scheduled.name.clone(), now);
                    kept.queue.push(event);
                }
                match next_after {
                    Some(next) => {
                        let entry = kept
                            .scheduled
                            .get_mut(&scheduled.name)
                            .expect("just seen");
                        entry.next = next;
                        entry.last = Some(now);
                    }
                    None => {
                        kept.scheduled.remove(&scheduled.name);
                    }
                }
            }
            fired_any
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_wire_rejects_invalid_name_note_when_and_days() {
        let err = |value: serde_json::Value| {
            serde_json::from_value::<Plan>(value)
                .unwrap_err()
                .to_string()
        };
        assert!(
            err(json!({ "name": "Check", "note": "n", "in": "1h" }))
                .contains("cannot name")
        );
        assert!(
            err(json!({ "name": "x", "note": " ", "in": "1h" }))
                .contains("note")
        );
        assert!(err(json!({ "name": "x", "note": "n" })).contains("Say when"));
        assert!(
            err(json!({ "name": "x", "note": "n", "in": "1h", "every": "1h" }))
                .contains("Say when")
        );
        assert!(
            err(json!({
                "name": "x",
                "note": "n",
                "at": "09:00",
                "days": ["Someday"],
            }))
            .contains("not a day")
        );
    }
}

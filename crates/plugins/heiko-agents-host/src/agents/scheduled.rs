//! What an agent schedules for itself from its conversation (ADR 0037,
//! ADR 0070): once, or again and again, kept in heiko's state beside its
//! queue rather than in its `src/agent.luau`. Validation and next-due
//! calculation are delegated to `heiko.agent-policy`.

use serde::Deserialize;
use serde_json::json;
use heiko_agents::{
    Scheduled,
    When,
    event::{Event, Kind},
};
use heiko_ui_plugin::agent_policy::{
    PlanInput,
    ScheduleEvalInput,
    ValidatedWhen,
};

use super::{Agents, local_week};
use crate::{NAME, clock};

/// The most an agent may have scheduled at once: one that schedules in
/// a loop stops here, not at its cap.
pub const MAX_SCHEDULED: usize = 100;

/// What an agent asks to schedule: a name, a note, and exactly one of
/// `in` or `on` (once) or `every` or `at` (again and again).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub name: String,
    pub note: String,
    /// Once, after this long: `"2h"`.
    #[serde(default, rename = "in")]
    pub after: Option<String>,
    /// Once, at this local date and time: `"2026-10-13 09:00"`.
    #[serde(default)]
    pub on: Option<String>,
    /// Every interval: `"15m"`.
    #[serde(default)]
    pub every: Option<String>,
    /// At a local time each day: `"09:00"`.
    #[serde(default)]
    pub at: Option<String>,
    /// With `at`, the days: `Mon` to `Sun`; none is every day.
    #[serde(default)]
    pub days: Vec<String>,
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
        let trimmed_name = plan.name.trim().to_owned();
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
            .with_kept(agent, |kept| {
                (
                    kept.scheduled.len(),
                    kept.scheduled.contains_key(&trimmed_name),
                )
            })
            .await;
        let on_parsed = plan
            .on
            .as_deref()
            .and_then(|on| clock::parse_local(clock, on));
        let on_local = on_parsed.map(|at| clock::local(clock, at));
        let on_example = clock::local(clock, now.saturating_add(86_400));
        let (day_midnights, day_weekdays) = local_week(clock, now);

        let validated = policy
            .validate_plan(PlanInput {
                name: plan.name,
                note: plan.note,
                after: plan.after,
                on: plan.on,
                on_parsed,
                on_local,
                on_example,
                every: plan.every,
                at: plan.at,
                days: plan.days,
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
                kept.scheduled
                    .insert(validated.name, scheduled.clone());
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
            .with_kept(agent, |kept| kept.scheduled.values().cloned().collect())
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
            .with_kept(agent, |kept| {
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
                    let (midnights, weekdays) = if scheduled.next > now {
                        local_week(self.0.clock.as_ref(), scheduled.next)
                    } else {
                        (day_midnights.clone(), day_weekdays.clone())
                    };
                    match policy
                        .next_due(ScheduleEvalInput {
                            every: Some(every.clone()),
                            at: None,
                            days: Vec::new(),
                            after: now,
                            fired_due: Some(scheduled.next),
                            day_midnights: midnights,
                            day_weekdays: weekdays,
                        })
                        .await
                    {
                        Ok(next) => Some(next),
                        Err(error) => {
                            eprintln!(
                                "{NAME}: {agent}: scheduled `{}`: {error}",
                                scheduled.name
                            );
                            None
                        }
                    }
                }
                When::Daily { at, days } => {
                    let (midnights, weekdays) = if scheduled.next > now {
                        local_week(self.0.clock.as_ref(), scheduled.next)
                    } else {
                        (day_midnights.clone(), day_weekdays.clone())
                    };
                    match policy
                        .next_due(ScheduleEvalInput {
                            every: None,
                            at: Some(at.clone()),
                            days: days.clone(),
                            after: now,
                            fired_due: Some(scheduled.next),
                            day_midnights: midnights,
                            day_weekdays: weekdays,
                        })
                        .await
                    {
                        Ok(next) => Some(next),
                        Err(error) => {
                            eprintln!(
                                "{NAME}: {agent}: scheduled `{}`: {error}",
                                scheduled.name
                            );
                            None
                        }
                    }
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

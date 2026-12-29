//! Declared and agent-created schedules share the same local clock and cadence.

use serde_json::json;

use super::{AgentId, Agents};
use crate::{
    NAME,
    Plan,
    Scheduled,
    TimerAction,
    When,
    clock,
    event::{Event, Kind},
};

/// The most an agent may have scheduled at once: one that schedules in
/// a loop stops here, not at its cap.
pub const MAX_SCHEDULED: usize = 100;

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
        agent: AgentId,
        plan: Plan,
    ) -> Result<Made, String> {
        let name = plan.name();
        // Serialize the live trigger check and timer insertion with activation.
        let slot = self.0.store.slot(agent);
        let _guard = slot.publishing.lock().await;
        if self.0.registry.live(agent).is_some_and(|live| {
            live.declared
                .triggers
                .iter()
                .any(|known| known.name == name)
        }) {
            return Err(format!(
                "`{name}` is a trigger of yours already: name it otherwise"
            ));
        }
        let scheduled = plan.resolve(self.0.clock.as_ref())?;
        let made = self
            .0
            .store
            .transact(agent, |kept| {
                if kept.scheduled.len() >= MAX_SCHEDULED
                    && !kept.scheduled.contains_key(&scheduled.name)
                {
                    return Err(anyhow::anyhow!(
                        "You have {MAX_SCHEDULED} scheduled. Cancel some first"
                    ));
                }
                let replaced = kept
                    .scheduled
                    .insert(scheduled.name.clone(), scheduled.timer.clone())
                    .is_some();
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
        agent: AgentId,
        name: &heiko_ui_plugin::agents::TimerName,
    ) -> anyhow::Result<bool> {
        let gone = self
            .0
            .store
            .update(agent, |kept| kept.scheduled.remove(name))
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
        agent: AgentId,
    ) -> anyhow::Result<Vec<Scheduled>> {
        self.0.store.read(agent, crate::state::Kept::timers).await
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
}

impl crate::state::Kept {
    pub(super) fn timers(&self) -> Vec<Scheduled> {
        let mut timers: Vec<_> = self
            .scheduled
            .iter()
            .map(|(name, timer)| Scheduled {
                name: name.clone(),
                timer: timer.clone(),
            })
            .collect();
        // Stable sort preserves the map's tie break by name.
        timers.sort_by_key(|s| s.timer.next);
        timers
    }

    pub(super) fn due(&self, active: bool, now: i64) -> bool {
        (active
            && self
                .cursors
                .schedules
                .values()
                .any(|timer| timer.next <= now))
            || self.scheduled.values().any(|timer| {
                timer.next <= now
                    && !(self.paused() && timer.action == TimerAction::Notify)
            })
    }

    /// Advance timers together with their effects in the tick transaction.
    pub(super) fn fire_due(
        &mut self,
        agent: AgentId,
        clock: &dyn clock::Clock,
        now: i64,
    ) {
        let mut events = Vec::new();
        for (name, timer) in &mut self.cursors.schedules {
            let due = timer.next;
            if due > now {
                continue;
            }
            match timer.cadence.next(clock, due, now) {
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
        for event in events {
            self.enqueue(event);
        }
    }

    /// Personal reminders do not belong to a program edition.
    pub(super) fn fire_scheduled(
        &mut self,
        agent: AgentId,
        clock: &dyn clock::Clock,
        now: i64,
    ) {
        // A full reminder queue leaves timers due. Serve the oldest first,
        // breaking ties in favor of one-shots over recurring alerts.
        let paused = self.paused();
        let mut due: Vec<_> = self
            .scheduled
            .extract_if(.., |_, timer| {
                timer.next <= now
                    && !(paused && timer.action == TimerAction::Notify)
            })
            .collect();
        due.sort_by_key(|(_, timer)| {
            (timer.next, matches!(timer.when, When::Repeat(_)))
        });
        for (name, mut timer) in due {
            let at = timer.next;
            let next = match &timer.when {
                When::Once => None,
                When::Repeat(cadence) => match cadence.next(clock, at, now) {
                    Ok(next) => Some(next),
                    Err(e) => {
                        eprintln!("{NAME}: {agent}: {}: {e}", name.as_str());
                        self.scheduled.insert(name, timer);
                        continue;
                    }
                },
            };
            match timer.action {
                TimerAction::Notify => {
                    let Some(slot) = self.reminder(timer.id) else {
                        self.scheduled.insert(name, timer);
                        continue;
                    };
                    slot.post(self, now, timer.note.clone());
                }
                TimerAction::Wake => self.enqueue(Event {
                    trigger: name.as_str().to_owned(),
                    kind: Kind::Scheduled,
                    // A previous owner of this name may still be queued.
                    id: format!("timer:{}:{at}", timer.id),
                    at: now,
                    data: json!({
                        "note": timer.note,
                        "due": at,
                        "repeats": next.is_some(),
                    }),
                }),
            }
            if let Some(next) = next {
                timer.next = next;
                self.scheduled.insert(name, timer);
            }
        }
    }
}

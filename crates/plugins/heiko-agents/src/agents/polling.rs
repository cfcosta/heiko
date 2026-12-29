//! A poll either hands selected changes to the agent or produces a
//! reminder itself. Both commit their keys with their effects.

use serde::Deserialize;

use super::*;
use crate::{PollSource, ScheduleId, poll::Delivery};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Note {
    key: NoticeKey,
    text: crate::MessageText,
}

#[derive(Deserialize)]
#[serde(try_from = "String")]
struct NoticeKey(String);

impl TryFrom<String> for NoticeKey {
    type Error = &'static str;
    fn try_from(raw: String) -> Result<Self, Self::Error> {
        if raw.trim().is_empty() || raw.len() > 256 {
            return Err("Give the notification a key of 1 to 256 bytes");
        }
        Ok(Self(raw))
    }
}

enum Observation {
    Items(Vec<poll::Item>),
    Notify(ScheduleId, Note),
    Quiet,
}

impl poll::Polled {
    /// Reserve no slot during I/O, but do not start a request whose
    /// answer would be blocked. Recheck the slot on delivery.
    pub(super) fn due(&self, now: i64, kept: &Kept) -> bool {
        self.next.is_none_or(|at| at <= now)
            && match self.kind.action {
                Delivery::Wake => true,
                Delivery::Notify(timer) => kept.reminder(timer).is_some(),
            }
    }
}

impl Watch<poll::Active> {
    async fn observe(&self, result: Value) -> Result<Observation, String> {
        if result.to_string().len() > heiko_net::http::MAX_JSON_BYTES {
            return Err("the answer is longer than a poll reads".into());
        }
        let input = json!({"trigger":self.name,"result":result});
        match self.kind.action {
            Delivery::Wake => {
                let script = r#"return require("heiko")._poll_items(require("agent"), input.trigger, input.result)"#;
                poll::items(self.evaluate(script, input).await?)
                    .map(Observation::Items)
            }
            Delivery::Notify(timer) => {
                let script = r#"return require("heiko")._poll_notice(require("agent"), input.trigger, input.result)"#;
                let value = self.evaluate(script, input).await?;
                if value.as_object().is_some_and(|obj| obj.is_empty()) {
                    return Ok(Observation::Quiet);
                }
                let note: Note = serde_json::from_value(value)
                    .map_err(|e| format!("Invalid notification: {e}"))?;
                Ok(Observation::Notify(timer, note))
            }
        }
    }

    fn deliver(
        &self,
        kept: &mut Kept,
        result: Result<Observation, String>,
        now: i64,
    ) {
        // A pause or another notice can take the last slot during I/O.
        // Leave the key unconsumed until both it and the notice can commit.
        let slot = match &result {
            Ok(Observation::Notify(timer, _)) => kept.reminder(*timer),
            _ => None,
        };
        let Some(cursor) = self.cursor(kept, |k| &mut k.cursors.polls) else {
            return;
        };
        match result {
            Ok(Observation::Items(items)) => {
                for event in cursor.found(&self.name, items, now) {
                    kept.enqueue(event);
                }
            }
            Ok(Observation::Quiet) => cursor.succeeded(now),
            Ok(Observation::Notify(_, note)) => {
                if let Some(slot) = slot {
                    cursor.mark(note.key.0, now);
                    slot.post(kept, now, note.text);
                    kept.fired.insert(self.name.clone(), now);
                }
            }
            Err(error) => {
                eprintln!(
                    "{NAME}: {}'s poll {}: {error}",
                    self.agent, self.name
                );
                cursor.failed(error, now);
            }
        }
    }
}

impl Agents {
    /// Waits for in-flight polls to finish.
    pub async fn polls_settled(&self) {
        let mut tasks = self.0.tasks.lock().await;
        while tasks.join_next().await.is_some() {}
    }

    pub(super) async fn start_polls(
        &self,
        agent: AgentId,
        active: &Arc<Live>,
        due: Vec<(String, poll::Active)>,
    ) {
        if due.is_empty() {
            return;
        }
        let mut tasks = self.0.tasks.lock().await;
        for (name, kind) in due {
            let watch = Watch::bind(agent, name.clone(), kind, active);
            let agents = self.worker();
            self.0.polling.start(
                &mut tasks,
                (agent, active.edition, name),
                move |_| async move {
                    agents
                        .0
                        .shutdown
                        .run_until_cancelled(agents.run_poll(watch))
                        .await;
                },
            );
        }
    }

    async fn run_poll(&self, watch: Watch<poll::Active>) {
        let agent = watch.agent;
        let result = match &watch.kind.poll {
            PollSource::App(id) => self.registry().poll_app(agent, id).await,
            PollSource::Tool { name: tool, args } => {
                let args = args.clone().unwrap_or_else(|| json!({}));
                let Some(access) = self.server_access(agent) else {
                    return;
                };
                self.0.env.call_tool(&access, tool, args).await
            }
            PollSource::Http(spec) => {
                self.0.env.fetch(agent, spec.clone()).await
            }
        };
        let result = match result {
            Ok(value) => watch.observe(value).await,
            Err(error) => Err(error),
        };
        let now = self.0.clock.now();
        self.0
            .store
            .finish_poll(agent, watch.edition(), &watch.name, now, |cursor| {
                let result = match result {
                    Ok(Observation::Notify(_, note))
                        if cursor.knows(&note.key.0) =>
                    {
                        Ok(Observation::Quiet)
                    }
                    other => other,
                };
                if matches!(result, Ok(Observation::Quiet))
                    && cursor.error().is_none()
                {
                    return None;
                }
                Some(|kept: &mut Kept| watch.deliver(kept, result, now))
            })
            .await
            .unwrap_or_else(|e| eprintln!("{NAME}: {agent}: {e:#}"));
        self.0.env.refresh();
    }
}

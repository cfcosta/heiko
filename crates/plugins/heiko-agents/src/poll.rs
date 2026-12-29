//! An agent polls an app snapshot, a tool or an HTTP endpoint. A wake
//! trigger first learns the existing items, then wakes for each new key.
//! Notifications can fire on the first observation too. Both remember
//! the latest [`KEYS`] keys and are due immediately on restart.
//!
//! Failures appear on the agent's page. After [`BACK_OFF_AFTER`]
//! consecutive failures the poll waits four times as long, up to an hour.

use std::collections::{BTreeSet, VecDeque};

use heiko_net::{http, secrets::SecretStore};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::{
    Poll,
    ScheduleId,
    TimerAction,
    event::{Event, Kind},
};

/// How many keys a poll keeps: the oldest go first.
pub const KEYS: usize = 10_000;

/// How many failures in a row make a poll wait longer.
pub const BACK_OFF_AFTER: u32 = 3;

/// The longest a poll that keeps failing waits, unless its own interval
/// is longer.
const BACK_OFF_MAX: i64 = 3600;

/// Only a notification channel owns an outstanding reminder. Its identity
/// survives restarts and code-only updates with the same declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivery<T = ScheduleId> {
    Wake,
    Notify(T),
}

impl<T> Delivery<T> {
    /// Only an active program can obtain a real reminder slot.
    pub(crate) fn new(action: TimerAction, slot: impl FnOnce() -> T) -> Self {
        match action {
            TimerAction::Wake => Self::Wake,
            TimerAction::Notify => Self::Notify(slot()),
        }
    }
}

pub(crate) type Active = Poll<Delivery>;

/// What heiko keeps of one poll across restarts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Polled {
    /// What it polls: a poll that changes starts over.
    pub kind: Active,
    /// Process-local. Every poll is due immediately after startup.
    #[serde(skip)]
    pub next: Option<i64>,
    /// No baseline means even a first empty result seeds the cursor.
    seen: Option<VecDeque<String>>,
    failure: Option<Failure>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Failure {
    attempts: std::num::NonZeroU32,
    error: PollFailure,
}

/// A response, URL or callback error can contain secrets or untrusted text.
/// Only record the stage of the failure.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PollFailure {
    Process,
    #[serde(other)]
    Read,
}

impl Polled {
    pub fn new(kind: Poll) -> Self {
        let action = Delivery::new(kind.action, ScheduleId::allocate);
        Self {
            kind: Poll {
                action,
                poll: kind.poll,
                every: kind.every,
            },
            next: None,
            seen: None,
            failure: None,
        }
    }

    pub(crate) fn matches(&self, declared: &Poll) -> bool {
        let action = match self.kind.action {
            Delivery::Wake => TimerAction::Wake,
            Delivery::Notify(_) => TimerAction::Notify,
        };
        self.kind.poll == declared.poll
            && self.kind.every == declared.every
            && action == declared.action
    }

    pub fn error(&self) -> Option<&str> {
        use crate::PollSource;
        Some(match self.failure.as_ref()?.error {
            PollFailure::Process => {
                "The program couldn't process the result. Check its poll function."
            }
            PollFailure::Read => match self.kind.poll {
                PollSource::Github(_) => {
                    "Couldn't read GitHub. Check the number, connection and repository access."
                }
                PollSource::App(_) => {
                    "Couldn't read the app. Check that it is published."
                }
                PollSource::Tool { .. } => {
                    "Couldn't run the tool. Check its connection and access."
                }
                PollSource::Http(_) => {
                    "Couldn't read the service. Check its connection and access."
                }
            },
        })
    }

    /// Takes one result's `items` (key and item), and gives the events
    /// of those it had not seen; the first result gives none. `now` is
    /// when the result came; it polls next `every` from then.
    pub(crate) fn found(
        &mut self,
        trigger: &str,
        items: Vec<Item>,
        now: i64,
    ) -> Vec<Event> {
        let primed = self.seen.is_some();
        let seen = self.seen.get_or_insert_default();
        let mut known: BTreeSet<_> = seen.iter().map(String::as_str).collect();
        let fresh: Vec<_> = items
            .iter()
            .map(|entry| known.insert(entry.key.as_str()))
            .collect();
        let mut events = Vec::new();
        for (Item { key, item }, fresh) in items.into_iter().zip(fresh) {
            if !fresh {
                continue;
            }
            if primed {
                events.push(Event {
                    trigger: trigger.to_owned(),
                    kind: Kind::Poll,
                    id: format!("{trigger}:{key}"),
                    at: now,
                    data: item,
                });
            }
            seen.push_back(key);
        }
        self.succeeded(now);
        events
    }

    pub(crate) fn knows(&self, key: &str) -> bool {
        self.seen
            .as_ref()
            .is_some_and(|keys| keys.iter().any(|k| k == key))
    }

    /// A notice uses the first observation too. Remember a key only in
    /// the same transaction as placing its reminder.
    pub(crate) fn mark(&mut self, key: String, now: i64) {
        self.seen.get_or_insert_default().push_back(key);
        self.succeeded(now);
    }

    pub(crate) fn succeeded(&mut self, now: i64) {
        if let Some(seen) = self.seen.as_mut() {
            seen.drain(..seen.len().saturating_sub(KEYS));
        }
        self.failure = None;
        self.reschedule(now);
    }

    pub(crate) fn reschedule(&mut self, now: i64) {
        self.next = Some(now.saturating_add(self.kind.every.seconds()));
    }

    /// Notes that a poll failed with `error` at `now`.
    pub(crate) fn failed(&mut self, error: PollFailure, now: i64) {
        let attempts = self
            .failure
            .as_ref()
            .map_or(std::num::NonZeroU32::MIN, |old| {
                old.attempts.saturating_add(1)
            });
        self.failure = Some(Failure { attempts, error });
        let every = self.kind.every.seconds();
        let delay = if attempts.get() >= BACK_OFF_AFTER {
            (every * 4).min(BACK_OFF_MAX.max(every))
        } else {
            every
        };
        self.next = Some(now.saturating_add(delay));
    }
}

/// Makes the request a poll names, its secrets from `store`, and gives
/// what its `key` and `items` read: the answer as JSON when it is, else
/// its text. An answer that is not a success, is cut, or is too long to
/// read is a failure; every error is scrubbed of the secrets' values.
pub async fn fetch(store: &SecretStore, spec: &Value) -> Result<Value, String> {
    let fetched = http::fetch(
        &http::client(),
        Some(store),
        spec,
        &CancellationToken::new(),
    )
    .await?;
    if !(200..300).contains(&fetched.status) {
        let body: String = fetched.body.chars().take(200).collect();
        return Err(format!("the answer was {}: {body}", fetched.status));
    }
    if fetched.cut || fetched.body.len() > http::MAX_JSON_BYTES {
        return Err(format!(
            "the answer is longer than a poll reads ({} KiB)",
            http::MAX_JSON_BYTES / 1024
        ));
    }
    Ok(fetched.json.unwrap_or(Value::String(fetched.body)))
}

/// Selected by the program. Keep the item as provided, including null.
#[derive(Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Item {
    key: String,
    item: Value,
}

pub(crate) fn items(found: Value) -> Result<Vec<Item>, String> {
    // An empty Luau table can also arrive as an object.
    if found.as_object().is_some_and(|map| map.is_empty()) {
        return Ok(Vec::new());
    }
    serde_json::from_value(found)
        .map_err(|e| format!("Invalid poll items: {e}"))
}

#[cfg(test)]
mod tests {
    use hegel::generators as gs;
    use serde_json::json;

    use super::*;

    fn poll() -> Polled {
        Polled::new(Poll {
            action: TimerAction::Wake,
            every: "10m".parse().unwrap(),
            poll: crate::PollSource::Tool {
                name: "t".into(),
                args: None,
            },
        })
    }

    fn keyed(keys: &[&str]) -> Vec<Item> {
        keys.iter()
            .map(|key| Item {
                key: (*key).to_owned(),
                item: json!({ "id": key }),
            })
            .collect()
    }

    /// A poll's first result only records its keys; each later one fires,
    /// in order, the items whose key it does not hold, once each, and it
    /// holds the last [`KEYS`] keys it saw, so a key it let go fires
    /// again. Every result sets the next poll an interval on. Model: the
    /// keys held, as a queue, oldest first. The first result may fill the
    /// queue nearly to its bound, so later ones push keys out.
    #[hegel::test(test_cases = 100)]
    fn a_poll_fires_each_key_it_does_not_hold_once(tc: hegel::TestCase) {
        let fill = tc.draw(hegel::one_of!(
            gs::integers::<usize>().max_value(8),
            gs::integers::<usize>().min_value(KEYS - 8).max_value(KEYS),
        ));
        let results: Vec<Vec<&str>> = tc.draw(
            gs::vecs(
                // `f0` and `f1` are the oldest of the first result's
                // fillers: the first to be let go.
                gs::vecs(gs::sampled_from(vec!["a", "b", "c", "f0", "f1"]))
                    .max_size(6),
            )
            .min_size(1)
            .max_size(5),
        );
        let fillers: Vec<String> = (0..fill).map(|n| format!("f{n}")).collect();
        let mut polled = poll();
        let mut held: VecDeque<String> = VecDeque::new();
        for (n, result) in results.iter().enumerate() {
            let mut keys: Vec<&str> = result.clone();
            if n == 0 {
                keys.splice(0..0, fillers.iter().map(String::as_str));
            }
            let now = 1_000 * n as i64;
            let events = polled.found("r", keyed(&keys), now);
            let mut fired = Vec::new();
            if n == 0 {
                // Distinct, and the first held: each is new.
                held.extend(fillers.iter().cloned());
            }
            for key in result {
                if held.iter().any(|kept| kept.as_str() == *key) {
                    continue;
                }
                held.push_back((*key).to_owned());
                if n > 0 {
                    fired.push(*key);
                }
            }
            while held.len() > KEYS {
                held.pop_front();
            }
            if fill > 8 && fired.iter().any(|key| key.starts_with('f')) {
                tc.event("a key let go fires again");
            }
            let ids: Vec<String> =
                fired.iter().map(|key| format!("r:{key}")).collect();
            assert_eq!(
                events.iter().map(|e| e.id.clone()).collect::<Vec<_>>(),
                ids
            );
            for (event, key) in events.iter().zip(&fired) {
                assert_eq!(event.kind, Kind::Poll);
                assert_eq!(event.at, now);
                assert_eq!(event.data, json!({ "id": key }));
            }
            assert_eq!(polled.seen.as_ref(), Some(&held));
            assert_eq!(polled.next, Some(now + 600));
        }
    }

    #[test]
    fn items_read_as_luau_gives_them() {
        assert_eq!(items(json!({})), Ok(Vec::new()));
        assert_eq!(
            items(json!([{ "key": "1", "item": { "n": 1 } }])),
            Ok(vec![Item {
                key: "1".to_owned(),
                item: json!({ "n": 1 })
            }])
        );
        assert!(items(json!("x")).is_err());
        assert!(items(json!([{"key":"a"}])).is_err());
    }
}

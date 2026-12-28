//! An agent's polls (ADR 0037): a tool or an HTTP request, made every
//! interval, that fires once per item whose key it has not seen.
//!
//! A poll keeps the keys it saw, the last [`KEYS`]. Its first poll only
//! records them, so a new poll does not fire once for everything already
//! there. Every poll runs at once when heiko starts. One that fails fires
//! nothing and says why on the agent's page; after [`BACK_OFF_AFTER`]
//! failures in a row it waits four times as long, at most an hour.

use std::collections::{BTreeSet, VecDeque};

use heiko_net::{http, secrets::SecretStore};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    Poll,
    event::{Event, Kind},
};

/// How many keys a poll keeps: the oldest go first.
pub const KEYS: usize = 10_000;

/// How many failures in a row make a poll wait longer.
pub const BACK_OFF_AFTER: u32 = 3;

/// The longest a poll that keeps failing waits, unless its own interval
/// is longer.
const BACK_OFF_MAX: i64 = 3600;

/// What heiko keeps of one poll across restarts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Polled {
    /// What it polls: a poll that changes starts over.
    pub kind: Poll,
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
    error: String,
}

impl Polled {
    pub fn new(kind: Poll) -> Self {
        Self {
            kind,
            next: None,
            seen: None,
            failure: None,
        }
    }

    pub fn error(&self) -> Option<&str> {
        self.failure.as_ref().map(|failure| failure.error.as_str())
    }

    /// Takes one result's `items` (key and item), and gives the events
    /// of those it had not seen; the first result gives none. `now` is
    /// when the result came; it polls next `every` from then.
    pub fn found(
        &mut self,
        trigger: &str,
        items: Vec<(String, Value)>,
        now: i64,
    ) -> Vec<Event> {
        let primed = self.seen.is_some();
        let seen = self.seen.get_or_insert_default();
        let mut known: BTreeSet<String> = seen.iter().cloned().collect();
        let mut events = Vec::new();
        for (key, item) in items {
            if !known.insert(key.clone()) {
                continue;
            }
            seen.push_back(key.clone());
            if primed {
                events.push(Event {
                    trigger: trigger.to_owned(),
                    kind: Kind::Poll,
                    id: format!("{trigger}:{key}"),
                    at: now,
                    data: item,
                });
            }
        }
        while seen.len() > KEYS {
            seen.pop_front();
        }
        self.failure = None;
        self.next = Some(now.saturating_add(self.kind.every.seconds()));
        events
    }

    /// Notes that a poll failed with `error` at `now`.
    pub fn failed(&mut self, error: String, now: i64) {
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

/// The items `found` holds, as `heiko._poll_items` gives them.
pub fn items(found: Value) -> Result<Vec<(String, Value)>, String> {
    let found = match found {
        // An empty table reads as an object.
        Value::Object(map) if map.is_empty() => return Ok(Vec::new()),
        Value::Array(found) => found,
        other => {
            return Err(format!("the poll's items are not a list: {other}"));
        }
    };
    found
        .into_iter()
        .map(|entry| {
            let key = entry
                .get("key")
                .and_then(Value::as_str)
                .ok_or("an item has no key")?
                .to_owned();
            Ok((key, entry.get("item").cloned().unwrap_or(json!(null))))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use hegel::generators as gs;

    use super::*;

    fn poll() -> Polled {
        Polled::new(Poll {
            source: "s".into(),
            every: "10m".parse().unwrap(),
            poll: crate::PollSource::Tool {
                name: "t".into(),
                args: None,
            },
        })
    }

    fn keyed(keys: &[&str]) -> Vec<(String, Value)> {
        keys.iter()
            .map(|key| ((*key).to_owned(), json!({ "id": key })))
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
            Ok(vec![("1".to_owned(), json!({ "n": 1 }))])
        );
        assert!(items(json!("x")).is_err());
    }
}

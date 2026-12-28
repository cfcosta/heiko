//! The store: JSON values a conversation's scripts keep for later
//! scripts.
//!
//! Each successful script publishes one write per changed key. A delete,
//! an inline JSON value (even null) and an authorized spill are distinct
//! on disk and in memory. Script data can never select a host operation.

use std::collections::BTreeMap;

use heiko_artifacts::Artifact;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The most JSON text one stored value may take, in bytes, when no artifact
/// store is configured.
pub const MAX_VALUE_BYTES: usize = 256 * 1024;

/// The most JSON text all stored values may take together, in bytes, when no
/// artifact store is configured.
pub const MAX_TOTAL_BYTES: usize = 1024 * 1024;

/// Default inline JSON byte threshold above which `store(key, value)` spills
/// transparently into `heiko-artifacts` when an artifact store is configured.
pub const INLINE_VALUE_BYTES: usize = 64 * 1024;

/// Durable grant record for an artifact published by codemode (spills,
/// `artifacts.write`, or spilled `store` values).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactGrantRecord {
    pub artifact: Artifact,
    pub source: String,
}

/// Folds `Record::Artifact` entries from codemode's persisted plugin records
/// into a map from raw artifact ID to its immutable [`Artifact`].
pub fn fold_artifacts(records: &[Value]) -> BTreeMap<String, Artifact> {
    let mut map = BTreeMap::new();
    for record in records {
        if record.get("kind").and_then(Value::as_str) != Some("artifact") {
            continue;
        }
        if let Some(Record::Artifact(grant)) =
            heiko_agent::plugin::read_record(crate::PLUGIN, record)
        {
            map.insert(grant.artifact.id().to_owned(), grant.artifact);
        }
    }
    map
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stored {
    Inline(Value),
    Artifact(Artifact),
}

impl Stored {
    fn inline_bytes(&self) -> usize {
        match self {
            Self::Inline(value) => value.to_string().len(),
            Self::Artifact(_) => 0,
        }
    }
}

pub type Snapshot = BTreeMap<String, Stored>;

/// A missing key means unchanged. A present `None` means deleted.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Writes {
    pub changes: BTreeMap<String, Option<Stored>>,
}

/// What heiko-codemode publishes: a script's store writes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum Record {
    Store(Writes),
    Inference(crate::inference_trace::Record),
    Artifact(ArtifactGrantRecord),
    Context {
        #[serde(default)]
        digest: Option<String>,
    },
}

/// Public counts for the final operation on each key of a committed script.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub saved: usize,
    pub deleted: usize,
}

impl Writes {
    pub fn receipt(&self) -> Receipt {
        let saved = self
            .changes
            .values()
            .filter(|value| value.is_some())
            .count();
        Receipt {
            saved,
            deleted: self.changes.len() - saved,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    pub fn apply(&self, snapshot: &mut Snapshot) {
        for (key, change) in &self.changes {
            match change {
                Some(value) => {
                    snapshot.insert(key.clone(), value.clone());
                }
                None => {
                    snapshot.remove(key);
                }
            }
        }
    }
}

/// Folds `records`, oldest first, into a snapshot. Records of another
/// shape are skipped.
pub fn fold(records: &[Value]) -> Snapshot {
    let mut snapshot = Snapshot::new();
    for record in records.iter().filter(|record| {
        record.get("kind").and_then(Value::as_str) == Some("store")
    }) {
        if let Some(Record::Store(writes)) =
            heiko_agent::plugin::read_record(crate::PLUGIN, record)
        {
            writes.apply(&mut snapshot);
        }
    }
    snapshot
}

/// Keep only the initial snapshot and each key's last change.
#[derive(Debug, Clone, Default)]
pub struct Store {
    initial: Snapshot,
    writes: Writes,
    inline_bytes: usize,
}

pub enum Save {
    Done,
    Spill(Vec<u8>),
}

impl Store {
    pub fn new(initial: Snapshot) -> Self {
        let inline_bytes = initial.values().map(Stored::inline_bytes).sum();
        Self {
            initial,
            inline_bytes,
            writes: Writes::default(),
        }
    }

    pub fn load(&self, key: &str) -> Option<&Stored> {
        match self.writes.changes.get(key) {
            None => self.initial.get(key),
            Some(change) => change.as_ref(),
        }
    }

    fn without(&self, key: &str) -> usize {
        self.inline_bytes - self.load(key).map_or(0, Stored::inline_bytes)
    }

    /// A spill changes no state until the host publishes the grant.
    pub fn store(
        &mut self,
        key: &str,
        value: Option<Value>,
        spill_above: Option<usize>,
    ) -> Result<Save, String> {
        let mut total = self.without(key);
        let change = if let Some(value) = value {
            let bytes = serde_json::to_vec(&value)
                .map_err(|e| format!("store(): {e}"))?;
            let size = bytes.len();
            total += size;
            if let Some(limit) = spill_above
                && (size > limit.min(MAX_VALUE_BYTES)
                    || total > MAX_TOTAL_BYTES)
            {
                return Ok(Save::Spill(bytes));
            }
            if size > MAX_VALUE_BYTES {
                return Err(format!(
                    "store: the value for `{key}` is {size} bytes of \
                     JSON; one value may be at most {MAX_VALUE_BYTES}"
                ));
            }
            if total > MAX_TOTAL_BYTES {
                return Err(format!(
                    "store: keeping `{key}` would make the store {total} \
                     bytes of JSON; it may be at most {MAX_TOTAL_BYTES}"
                ));
            }
            Some(Stored::Inline(value))
        } else {
            None
        };
        self.writes.changes.insert(key.to_owned(), change);
        self.inline_bytes = total;
        Ok(Save::Done)
    }

    pub fn spilled(&mut self, key: String, artifact: Artifact) {
        self.inline_bytes = self.without(&key);
        self.writes
            .changes
            .insert(key, Some(Stored::Artifact(artifact)));
    }

    pub fn writes(&self) -> &Writes {
        &self.writes
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn spill_has_the_same_quota_before_and_after_replay() {
        let mut store = Store::default();
        let artifact: Artifact = serde_json::from_value(json!({
            "id":"0199b283-f06a-722b-8c75-476700ee3488",
            "digest":"a".repeat(64), "size_bytes": 4_000_000
        }))
        .unwrap();
        store.store("a", Some(Value::Null), None).unwrap();
        let pending =
            store.store("a", Some(json!("too large")), Some(3)).unwrap();
        assert!(matches!(pending, Save::Spill(_)));
        assert_eq!(store.load("a"), Some(&Stored::Inline(Value::Null)));
        store.spilled("a".into(), artifact.clone());
        store.store("b", Some(Value::Null), None).unwrap();
        store.store("c", None, None).unwrap();
        let record =
            serde_json::to_value(Record::Store(store.writes.clone())).unwrap();
        let mut reopened = Store::new(fold(&[record]));
        for view in [&mut store, &mut reopened] {
            assert_eq!(
                view.load("a"),
                Some(&Stored::Artifact(artifact.clone()))
            );
            assert_eq!(view.load("b"), Some(&Stored::Inline(Value::Null)));
            assert_eq!(view.load("c"), None);
            view.store("b", None, None).unwrap();
            for i in 0..MAX_TOTAL_BYTES / MAX_VALUE_BYTES {
                let value = json!("x".repeat(MAX_VALUE_BYTES - 2));
                assert!(matches!(
                    view.store(&i.to_string(), Some(value), None),
                    Ok(Save::Done)
                ));
            }
            assert!(view.store("c", Some(Value::Null), None).is_err());
            assert!(matches!(
                view.store("c", Some(Value::Null), Some(MAX_VALUE_BYTES)),
                Ok(Save::Spill(_))
            ));
            assert_eq!(view.load("c"), None);
        }
    }
}

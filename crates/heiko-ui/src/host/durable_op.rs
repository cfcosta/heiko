//! Shared durable multi-repository operation primitives:
//! - [`StoreJournal`]: SQLite `Entry::Plugin` WAL / latest-record reader (used
//!   by PR shipping records).
//! - [`MultiRepoPermit`]: typed guard returned by sorted multi-repo lifecycle
//!   locking so concurrent multi-repository operations never AB/BA deadlock.
//! - Shared `WORKSPACE_PLUGIN` [`Link`] entry construction and batch appending.

use std::marker::PhantomData;

use heiko_agent::tool::RunId;
use heiko_store::{Entry, Store, TurnUsage};
use serde::{Serialize, de::DeserializeOwned};

/// Guard holding lifecycle locks across a sorted, deduplicated set of
/// repositories acquired via [`super::Host::lock_repos_sorted`].
#[must_use]
pub(super) struct MultiRepoPermit {
    _guards: Vec<tokio::sync::OwnedMutexGuard<()>>,
}

impl MultiRepoPermit {
    pub(super) fn new(guards: Vec<tokio::sync::OwnedMutexGuard<()>>) -> Self {
        Self { _guards: guards }
    }
}

/// Append-only SQLite plugin-entry journal for durable per-run intents and
/// progress records (`LANDING_INTENT`, `LANDING_RECORD`, `SHIPPED_RECORD`).
pub(super) struct StoreJournal<T> {
    plugin: &'static str,
    _marker: PhantomData<T>,
}

impl<T> StoreJournal<T> {
    pub(super) const fn new(plugin: &'static str) -> Self {
        Self {
            plugin,
            _marker: PhantomData,
        }
    }
}

impl<T: Serialize> StoreJournal<T> {
    pub(super) fn entry(&self, value: &T) -> anyhow::Result<Entry> {
        Ok(Entry::Plugin {
            plugin: self.plugin.to_owned(),
            body: serde_json::to_string(value)?,
        })
    }

    pub(super) async fn append(
        &self,
        store: &Store,
        run: &RunId,
        value: &T,
    ) -> anyhow::Result<()> {
        let entry = self.entry(value)?;
        store
            .append_turn(&run.0, &[entry], TurnUsage::default())
            .await?;
        Ok(())
    }
}

impl<T: DeserializeOwned> StoreJournal<T> {
    pub(super) async fn latest_for(
        &self,
        store: &Store,
        run: &RunId,
    ) -> Option<T> {
        let entries = store.plugin_entries(&run.0, self.plugin).await.ok()?;
        entries
            .into_iter()
            .rev()
            .find_map(|(_, body)| serde_json::from_str::<T>(&body).ok())
    }

    /// Scans every run's entries for this journal and retains only the latest
    /// record per logical key returned by `key`, preserving last-seen order.
    pub(super) async fn latest_everywhere_by<K: Eq>(
        &self,
        store: &Store,
        key: impl Fn(&RunId, &T) -> K,
    ) -> anyhow::Result<Vec<(RunId, T)>> {
        let entries = store.plugin_entries_everywhere(self.plugin).await?;
        let mut latest: Vec<(RunId, K, T)> = Vec::new();
        for (run, body) in entries {
            let Ok(value) = serde_json::from_str::<T>(&body) else {
                continue;
            };
            let run_id = RunId(run.into());
            let k = key(&run_id, &value);
            latest.retain(|(_, existing_key, _)| *existing_key != k);
            latest.push((run_id, k, value));
        }
        Ok(latest
            .into_iter()
            .map(|(run, _, value)| (run, value))
            .collect())
    }
}

#[cfg(test)]
#[allow(clippy::disallowed_methods, reason = "tokio::test runtime")]
mod tests {
    use super::*;

    #[derive(
        Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize,
    )]
    struct DummyOp {
        id: String,
        step: u32,
    }

    #[tokio::test]
    async fn store_journal_latest_everywhere_collapses_by_key() {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let r1 = RunId("r1".into());
        let r2 = RunId("r2".into());
        store
            .create_run(&heiko_store::NewRun {
                id: "r1",
                workflow_id: None,
                agent: "coder",
                kind: heiko_store::RunKind::Root,
                model: "m",
                turns: 0,
            })
            .await
            .unwrap();
        store
            .create_run(&heiko_store::NewRun {
                id: "r2",
                workflow_id: None,
                agent: "coder",
                kind: heiko_store::RunKind::Root,
                model: "m",
                turns: 0,
            })
            .await
            .unwrap();

        let journal = StoreJournal::<DummyOp>::new("test-op");
        journal
            .append(
                &store,
                &r1,
                &DummyOp {
                    id: "a".into(),
                    step: 1,
                },
            )
            .await
            .unwrap();
        journal
            .append(
                &store,
                &r2,
                &DummyOp {
                    id: "b".into(),
                    step: 1,
                },
            )
            .await
            .unwrap();
        journal
            .append(
                &store,
                &r1,
                &DummyOp {
                    id: "a".into(),
                    step: 2,
                },
            )
            .await
            .unwrap();

        assert_eq!(
            journal.latest_for(&store, &r1).await,
            Some(DummyOp {
                id: "a".into(),
                step: 2
            })
        );
        let mut latest = journal
            .latest_everywhere_by(&store, |_, op| op.id.clone())
            .await
            .unwrap();
        latest.sort_by(|a, b| a.0.0.cmp(&b.0.0));
        assert_eq!(
            latest,
            vec![
                (
                    r1,
                    DummyOp {
                        id: "a".into(),
                        step: 2
                    }
                ),
                (
                    r2,
                    DummyOp {
                        id: "b".into(),
                        step: 1
                    }
                ),
            ]
        );
    }
}

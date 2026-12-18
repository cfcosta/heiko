//! Shared durable multi-repository operation primitives:
//! - [`FileJournal`]: atomic JSON file WAL (used by megamerge workspace ops).
//! - [`StoreJournal`]: SQLite `Entry::Plugin` WAL / latest-record reader (used
//!   by landing intents, landing records, and PR shipping records).
//! - [`MultiRepoPermit`]: typed guard returned by sorted multi-repo lifecycle
//!   locking so concurrent multi-repository operations never AB/BA deadlock.
//! - Shared `WORKSPACE_PLUGIN` [`Link`] entry construction and batch appending.

use std::{marker::PhantomData, path::PathBuf};

use heiko_agent::tool::RunId;
use heiko_store::{Entry, Store, TurnUsage};
use heiko_ui_plugin::vcs::{Link, WORKSPACE_PLUGIN};
use serde::{Serialize, de::DeserializeOwned};

use super::write_atomic;
use crate::view::{LANDING_RECORD, LandingRecord};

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

    pub(super) fn empty() -> Self {
        Self {
            _guards: Vec::new(),
        }
    }
}

/// Atomic JSON file journal backed by [`write_atomic`].
///
/// Writes go to a synced owner-only temporary file in the same directory and
/// atomically replace the target path, so crash recovery either sees the
/// previous committed state or the new one.
pub(super) struct FileJournal<T> {
    path: PathBuf,
    _marker: PhantomData<T>,
}

impl<T> FileJournal<T> {
    pub(super) fn new(path: PathBuf) -> Self {
        Self {
            path,
            _marker: PhantomData,
        }
    }

    pub(super) async fn clear(&self) {
        let _ = tokio::fs::remove_file(&self.path).await;
    }
}

impl<T: Serialize> FileJournal<T> {
    pub(super) async fn save(&self, value: &T) -> anyhow::Result<()> {
        let bytes = serde_json::to_vec_pretty(value)?;
        write_atomic(&self.path, &bytes).await
    }
}

impl<T: DeserializeOwned> FileJournal<T> {
    pub(super) async fn load(&self) -> anyhow::Result<Option<T>> {
        match tokio::fs::read(&self.path).await {
            Ok(raw) => Ok(Some(serde_json::from_slice(&raw)?)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.into()),
        }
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
    pub(super) async fn all_for(
        &self,
        store: &Store,
        run: &RunId,
    ) -> anyhow::Result<Vec<T>> {
        Ok(store
            .plugin_entries(&run.0, self.plugin)
            .await?
            .into_iter()
            .filter_map(|(_, body)| serde_json::from_str::<T>(&body).ok())
            .collect())
    }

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

/// Encodes a [`Link`] as a [`WORKSPACE_PLUGIN`] store entry.
pub(super) fn workspace_link_entry(link: &Link) -> anyhow::Result<Entry> {
    Ok(Entry::Plugin {
        plugin: WORKSPACE_PLUGIN.to_owned(),
        body: serde_json::to_string(link)?,
    })
}

/// Appends a single [`WORKSPACE_PLUGIN`] [`Link`] record to `run`.
pub(super) async fn append_workspace_link(
    store: &Store,
    run: &RunId,
    link: &Link,
) -> anyhow::Result<()> {
    let entry = workspace_link_entry(link)?;
    store
        .append_turn(&run.0, &[entry], TurnUsage::default())
        .await?;
    Ok(())
}

/// Appends a landing's [`WORKSPACE_PLUGIN`] links (oldest first) together with
/// its [`LANDING_RECORD`] in a single durable store write on `parent`.
pub(super) async fn append_landing_links_and_record(
    store: &Store,
    parent: &RunId,
    turn: u32,
    parent_workspace: &str,
    link_from: Option<&str>,
    repo_id: Option<&str>,
    record: &LandingRecord,
) -> anyhow::Result<()> {
    let mut entries = record
        .landing
        .changes
        .iter()
        .rev()
        .map(|change| {
            let link = Link {
                turn,
                workspace: parent_workspace.to_owned(),
                commit_id: change.commit_id.clone(),
                change_id: change.change_id.clone(),
                changed: true,
                from: link_from.map(ToOwned::to_owned),
                snapshot: false,
                repo: repo_id.map(ToOwned::to_owned),
            };
            workspace_link_entry(&link)
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    entries.push(Entry::Plugin {
        plugin: LANDING_RECORD.to_owned(),
        body: serde_json::to_string(record)?,
    });
    store
        .append_turn(&parent.0, &entries, TurnUsage::default())
        .await?;
    Ok(())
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
    async fn file_journal_save_load_clear_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let journal = FileJournal::<DummyOp>::new(dir.path().join("op.json"));

        assert_eq!(journal.load().await.unwrap(), None);

        let first = DummyOp {
            id: "op-1".into(),
            step: 1,
        };
        journal.save(&first).await.unwrap();
        assert_eq!(journal.load().await.unwrap(), Some(first));

        let second = DummyOp {
            id: "op-1".into(),
            step: 2,
        };
        journal.save(&second).await.unwrap();
        assert_eq!(journal.load().await.unwrap(), Some(second));

        journal.clear().await;
        assert_eq!(journal.load().await.unwrap(), None);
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

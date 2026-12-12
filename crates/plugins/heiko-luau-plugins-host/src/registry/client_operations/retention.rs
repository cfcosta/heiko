//! Acknowledged receipt detail stays available for seven days.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use heiko_ui_client::operation::{OperationId, Outcome, Status};

use super::{Caller, Error, Registry};

const RETRY_WINDOW_SECS: i64 = 7 * 24 * 60 * 60;

pub(super) fn now_seconds() -> i64 {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    i64::try_from(seconds).unwrap_or(i64::MAX)
}

impl Registry {
    /// Confirms the authenticated caller durably received this exact result.
    /// Repeating the confirmation leaves its original expiry in place.
    pub(super) async fn confirm_records_consumption(
        &self,
        origin: &Caller,
        project: &str,
        id: OperationId,
        seen: Status,
        now: i64,
    ) -> Result<bool, Error> {
        if !matches!(&seen, Status::Terminal { version: 1, outcome } if *outcome != Outcome::Accepted)
        {
            return Ok(false);
        }
        if self.records_operation_status(origin, project, id).await? != seen {
            return Ok(false);
        }
        let index = self
            .stores()
            .client_operations()
            .await
            .map_err(Error::Storage)?;
        let Some(entry) = index.client_receipt(origin, id).await? else {
            return Ok(false);
        };
        index
            .start_receipt_retention(
                origin,
                &entry,
                now.saturating_add(RETRY_WINDOW_SECS),
            )
            .await
    }

    /// Compacts due detail while both stores retain the original request hash.
    pub(super) async fn prune_records_receipts(
        &self,
        now: i64,
    ) -> Result<usize, Error> {
        let stores = self.stores();
        let index = stores.client_operations().await.map_err(Error::Storage)?;
        let mut retired = 0;
        loop {
            let expired = index.expired_client_receipts(now).await?;
            if expired.is_empty() {
                return Ok(retired);
            }
            for due in expired {
                if let Some(provider) = &due.provider {
                    let records = stores
                        .of(provider, &due.project)
                        .await
                        .map_err(Error::Storage)?;
                    records.compact_client_receipt(&due, false).await?;
                }
                index.compact_client_receipt(&due, true).await?;
                retired += 1;
            }
        }
    }

    pub(crate) fn start_receipt_cleanup(
        &self,
        runtime: &tokio::runtime::Handle,
    ) {
        let weak = self.downgrade();
        let task = runtime.spawn(async move {
            loop {
                let Some(host) = weak.upgrade() else { return };
                if let Err(error) = host.prune_records_receipts(now_seconds()).await {
                    eprintln!("heiko-luau-plugins: could not compact client receipts: {error:?}");
                }
                drop(host);
                tokio::time::sleep(Duration::from_secs(3600)).await;
            }
        });
        self.track_task(task.abort_handle());
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, path::Path};

    use heiko_ui_client::operation::Frozen;
    use serde_json::json;
    use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};

    use super::*;
    use crate::{
        registry::{
            client_authority::tests::caller,
            client_operations::tests::{host, operation, record, seed},
        },
        store::Fuse,
    };

    async fn sqlite(file: &Path) -> SqlitePool {
        SqlitePool::connect_with(SqliteConnectOptions::new().filename(file))
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn client_receipt_retention_expires_only_consumed_results_and_preserves_replay_guards()
     {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        let (registry, candidate) = host(root, Fuse::never()).await;
        seed(&registry).await;
        let owner = caller("owner");
        let wrong = caller("guest");
        let good = operation(&candidate, "finish", BTreeMap::new());
        let pending = operation(&candidate, "finish", BTreeMap::new());
        let bad = operation(
            &candidate,
            "finish",
            [("unexpected".to_owned(), json!("private"))].into(),
        );
        let id = good.request().id;
        let pending_id = pending.request().id;
        let bad_id = bad.request().id;
        assert_eq!(
            registry.reserve_records_operation(&owner, &good).await,
            Ok(Outcome::Accepted)
        );
        assert_eq!(
            registry.reserve_records_operation(&owner, &pending).await,
            Ok(Outcome::Accepted)
        );
        assert_eq!(
            registry.reserve_records_operation(&owner, &bad).await,
            Ok(Outcome::Invalid)
        );
        let applied = registry
            .execute_records_operation(&owner, id)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(applied, Outcome::Applied { .. }));
        let summary = Status::Terminal {
            version: 1,
            outcome: applied.clone(),
        };
        let refusal = Status::Terminal {
            version: 1,
            outcome: Outcome::Invalid,
        };
        let epoch = 60_000;
        let expire = epoch + RETRY_WINDOW_SECS;
        assert!(
            !registry
                .confirm_records_consumption(
                    &wrong,
                    "work",
                    id,
                    summary.clone(),
                    0
                )
                .await
                .unwrap()
        );
        assert!(
            !registry
                .confirm_records_consumption(
                    &owner,
                    "elsewhere",
                    id,
                    summary.clone(),
                    epoch
                )
                .await
                .unwrap()
        );
        assert!(
            !registry
                .confirm_records_consumption(
                    &owner,
                    "work",
                    pending_id,
                    summary.clone(),
                    epoch
                )
                .await
                .unwrap()
        );
        assert!(
            !registry
                .confirm_records_consumption(
                    &owner,
                    "work",
                    id,
                    refusal.clone(),
                    epoch
                )
                .await
                .unwrap()
        );
        assert!(
            registry
                .confirm_records_consumption(
                    &owner,
                    "work",
                    id,
                    summary.clone(),
                    epoch
                )
                .await
                .unwrap()
        );
        assert!(
            registry
                .confirm_records_consumption(
                    &owner,
                    "work",
                    id,
                    summary.clone(),
                    epoch + 5
                )
                .await
                .unwrap()
        );
        assert!(
            registry
                .confirm_records_consumption(
                    &owner,
                    "work",
                    bad_id,
                    refusal.clone(),
                    epoch + 1
                )
                .await
                .unwrap()
        );
        drop(registry);

        let (reopened, _) = host(root, Fuse::never()).await;
        let row = record(&reopened).await;
        let started_before_pruning = reopened
            .stores()
            .client_operations()
            .await
            .unwrap()
            .client_receipt(&owner, id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            reopened.prune_records_receipts(expire - 1).await.unwrap(),
            0
        );
        assert_eq!(
            reopened
                .records_operation_status(&owner, "work", id)
                .await
                .unwrap(),
            summary
        );
        assert_eq!(reopened.prune_records_receipts(expire).await.unwrap(), 1);
        let domain = reopened.stores().of("first", "work").await.unwrap();
        assert_eq!(domain.complete_client_operation(&owner, &started_before_pruning, async |_| {
            panic!("a command which read admission before retirement must never execute")
        }).await, Ok(Outcome::NeedsReview));
        drop(domain);
        assert_eq!(
            reopened
                .records_operation_status(&owner, "work", bad_id)
                .await
                .unwrap(),
            refusal
        );
        assert_eq!(
            reopened
                .records_operation_status(&owner, "work", id)
                .await
                .unwrap(),
            Status::NeedsReview
        );
        assert_eq!(
            reopened
                .records_operation_status(&owner, "work", pending_id)
                .await
                .unwrap(),
            Status::Pending
        );
        assert_eq!(
            reopened.reserve_records_operation(&owner, &good).await,
            Ok(Outcome::NeedsReview)
        );
        let altered = std::str::from_utf8(good.bytes())
            .unwrap()
            .replace("\"base\"", "\"different\"");
        assert_eq!(
            reopened
                .reserve_records_operation(
                    &owner,
                    &Frozen::decode(altered.as_bytes()).unwrap()
                )
                .await,
            Err(Error::ChangedPayload),
        );
        assert!(matches!(
            reopened.execute_records_operation(&owner, pending_id).await,
            Ok(Some(Outcome::Conflict { .. }))
        ));
        assert_eq!(record(&reopened).await, row);
        assert_eq!(
            reopened.prune_records_receipts(expire + 1).await.unwrap(),
            1
        );
        assert_eq!(
            reopened.prune_records_receipts(expire + 1).await.unwrap(),
            0
        );
        assert_eq!(
            reopened.reserve_records_operation(&owner, &bad).await,
            Ok(Outcome::NeedsReview)
        );

        // Reset just the data to the first base and prove the retired
        // operation still cannot act. Then remove only the replay guards
        // in this disposable database to demonstrate the negative control.
        seed(&reopened).await;
        let before = record(&reopened).await;
        assert_eq!(
            reopened.reserve_records_operation(&owner, &good).await,
            Ok(Outcome::NeedsReview)
        );
        assert_eq!(
            reopened.execute_records_operation(&owner, id).await,
            Ok(None)
        );
        assert_eq!(record(&reopened).await, before);
        drop(reopened);
        for db in [
            root.join(".client-operations.db"),
            root.join("first/work.db"),
        ] {
            let pool = sqlite(&db).await;
            let deleted =
                sqlx::query("DELETE FROM client_retired WHERE operation = ?")
                    .bind(id.to_string())
                    .execute(&pool)
                    .await
                    .unwrap()
                    .rows_affected();
            assert_eq!(deleted, 1);
            pool.close().await;
        }
        let (faulty, _) = host(root, Fuse::never()).await;
        assert_eq!(
            faulty.reserve_records_operation(&owner, &good).await,
            Ok(Outcome::Accepted)
        );
        assert!(matches!(
            faulty.execute_records_operation(&owner, id).await,
            Ok(Some(Outcome::Applied { .. }))
        ));
        assert_ne!(
            record(&faulty).await,
            before,
            "without the replay guards a delayed duplicate writes again"
        );
    }
}

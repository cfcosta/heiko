//! An authenticated read of a previously accepted operation.

use heiko_ui_client::operation::{OperationId, Outcome, Status};

use super::{Access, Caller, call};
use crate::{
    registry::Registry,
    store::client_receipts::{Error, Receipt},
};

impl Registry {
    /// Reads the outcome without invoking the provider. The caller and host
    /// originate in the authenticated connection or trusted local window.
    pub async fn records_operation_status(
        &self,
        origin: &Caller,
        project: &str,
        id: OperationId,
    ) -> Result<Status, Error> {
        self.records_status_for(Access::Policy, origin, project, id)
            .await
    }

    pub(super) async fn records_status_for(
        &self,
        access: Access,
        origin: &Caller,
        project: &str,
        id: OperationId,
    ) -> Result<Status, Error> {
        if access.check_identity(origin).is_err() {
            return Ok(Status::NeedsReview);
        }
        let stores = self.stores();
        let index = stores.client_operations().await.map_err(Error::Storage)?;
        let Some(entry) = index.client_receipt(origin, id).await? else {
            return Ok(Status::NeedsReview);
        };
        if !self.can_read_receipt(access, origin, project, &entry) {
            return Ok(Status::NeedsReview);
        }
        if entry.outcome != Outcome::Accepted {
            return Ok(status(entry.outcome));
        }
        if entry.provider_digest.is_none() {
            return Ok(Status::NeedsReview);
        }
        let request = entry.operation.request();
        let Some(store) = stores
            .existing_client_project(request.pin.provider.as_str(), project)
            .await
            .map_err(Error::Storage)?
        else {
            return Ok(Status::Pending);
        };
        let Some(receipt) = store.client_receipt(origin, id).await? else {
            return Ok(Status::Pending);
        };
        if receipt.operation.hash() != entry.operation.hash() {
            return Ok(Status::NeedsReview);
        }
        if !self.can_read_receipt(access, origin, project, &entry) {
            return Ok(Status::NeedsReview);
        }
        Ok(status(receipt.outcome))
    }

    fn can_read_receipt(
        &self,
        access: Access,
        origin: &Caller,
        project: &str,
        entry: &Receipt,
    ) -> bool {
        let request = entry.operation.request();
        request.project == project
            && match access {
                Access::Policy => {
                    self.can_access_client_operation(origin, &call(request))
                }
                Access::Installed => {
                    self.can_access_installed_operation(origin, &call(request))
                }
            }
    }
}

fn status(outcome: Outcome) -> Status {
    match outcome {
        Outcome::Accepted => Status::Pending,
        Outcome::NeedsReview => Status::NeedsReview,
        outcome => Status::Terminal {
            version: 1,
            outcome,
        },
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};

    use super::*;
    use crate::{
        registry::{
            client_authority::tests::{caller, policy},
            client_operations::tests::{host, operation, record, seed},
        },
        store::Fuse,
    };

    #[tokio::test]
    async fn client_status_lookup_recovers_a_safe_answer_across_reopen_and_upgrade()
     {
        let dir = tempfile::tempdir().unwrap();
        let (first, provider) = host(dir.path(), Fuse::never()).await;
        seed(&first).await;
        let origin = caller("owner");
        let request = operation(&provider, "finish", BTreeMap::new());
        let id = request.request().id;
        assert_eq!(
            first
                .reserve_records_operation(&origin, &request)
                .await
                .unwrap(),
            Outcome::Accepted
        );
        assert_eq!(
            first
                .records_operation_status(&origin, "work", id)
                .await
                .unwrap(),
            Status::Pending
        );
        assert_eq!(record(&first).await["revision"], "base");
        let lost = first
            .execute_records_operation(&origin, id)
            .await
            .unwrap()
            .unwrap();
        let pending = operation(&provider, "finish", BTreeMap::new());
        first
            .reserve_records_operation(&origin, &pending)
            .await
            .unwrap();
        let stored = record(&first).await;
        drop(first);

        let (reopened, _) = host(dir.path(), Fuse::after(0)).await;
        reopened.0.state.write().unwrap().active.clear();
        let expected = Status::Terminal {
            version: 1,
            outcome: lost,
        };
        for _ in 0..3 {
            let answer = reopened
                .records_operation_status(&origin, "work", id)
                .await
                .unwrap();
            let public = serde_json::to_value(&answer).unwrap();
            assert_eq!(answer, expected);
            assert_eq!(
                public["outcome"]["resource"]["record"]["revision"],
                stored["revision"]
            );
            assert!(public["outcome"].get("payload").is_none());
            assert_eq!(
                reopened
                    .records_operation_status(
                        &origin,
                        "work",
                        pending.request().id
                    )
                    .await
                    .unwrap(),
                Status::Pending
            );
            assert_eq!(record(&reopened).await, stored);
        }
    }

    #[tokio::test]
    async fn client_status_lookup_hides_foreign_revoked_and_expired_entries() {
        let dir = tempfile::tempdir().unwrap();
        let (registry, provider) = host(dir.path(), Fuse::never()).await;
        seed(&registry).await;
        let command = operation(&provider, "finish", BTreeMap::new());
        let id = command.request().id;
        let owner = caller("owner");
        registry
            .reserve_records_operation(&owner, &command)
            .await
            .unwrap();
        registry
            .execute_records_operation(&owner, id)
            .await
            .unwrap();
        let stored = record(&registry).await;
        let mut wrong_host = owner.clone();
        wrong_host.host = "somewhere-else".to_owned();
        for (origin, project, key) in [
            (caller("guest"), "work", id),
            (owner.clone(), "home", id),
            (wrong_host, "work", id),
            (owner.clone(), "work", OperationId::new()),
        ] {
            assert_eq!(
                registry
                    .records_operation_status(&origin, project, key)
                    .await
                    .unwrap(),
                Status::NeedsReview
            );
        }
        let mut revoked = policy();
        revoked.grants.clear();
        registry.set_client_service_policy(revoked);
        assert_eq!(
            registry
                .records_operation_status(&owner, "work", id)
                .await
                .unwrap(),
            Status::NeedsReview
        );
        registry.set_client_service_policy(policy());

        // Model an expired terminal receipt while keeping the duplicate fence.
        let pool = SqlitePool::connect_with(
            SqliteConnectOptions::new()
                .filename(dir.path().join("first/work.db")),
        )
        .await
        .unwrap();
        assert_eq!(
            sqlx::query(
                "UPDATE client_receipts SET outcome = ? WHERE operation = ?"
            )
            .bind(json!({"status":"needs_review"}).to_string())
            .bind(id.to_string())
            .execute(&pool)
            .await
            .unwrap()
            .rows_affected(),
            1
        );
        pool.close().await;
        assert_eq!(
            registry
                .records_operation_status(&owner, "work", id)
                .await
                .unwrap(),
            Status::NeedsReview
        );
        assert_eq!(
            registry
                .execute_records_operation(&owner, id)
                .await
                .unwrap(),
            Some(Outcome::NeedsReview)
        );
        assert_eq!(record(&registry).await, stored);
    }
}

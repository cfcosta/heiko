//! Protected command receipts in the same database as plugin records.

use heiko_ui_client::operation::{Frozen, OperationId, Outcome};
use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};

use super::Kv;
use crate::registry::client_authority::Caller;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub operation: Frozen,
    pub outcome: Outcome,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    Accept,
    Invalid,
    Denied,
    Unsupported,
}

impl From<Admission> for Outcome {
    fn from(value: Admission) -> Self {
        match value {
            Admission::Accept => Self::Accepted,
            Admission::Invalid => Self::Invalid,
            Admission::Denied => Self::Denied,
            Admission::Unsupported => Self::Unsupported,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    ChangedPayload,
    InvalidOrigin,
    Storage(String),
}

impl From<sqlx::Error> for Error {
    fn from(error: sqlx::Error) -> Self {
        Self::Storage(error.to_string())
    }
}

pub(super) async fn create(pool: &sqlx::SqlitePool) -> Result<(), String> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS client_receipts (\
          host TEXT NOT NULL, principal TEXT NOT NULL, package TEXT NOT NULL, \
          operation TEXT NOT NULL, digest BLOB NOT NULL CHECK (length(digest) = 32), \
          payload BLOB NOT NULL, outcome TEXT NOT NULL, \
          PRIMARY KEY(host, principal, package, operation)) WITHOUT ROWID",
    )
    .execute(pool)
    .await
    .map_err(|error| error.to_string())?;
    Ok(())
}

impl Kv {
    /// Returns acceptance only after the receipt's transaction has committed.
    /// An authenticated origin may supply its same immutable operation again.
    pub async fn reserve_client_operation(
        &self,
        origin: &Caller,
        operation: &Frozen,
        admission: Admission,
    ) -> Result<Receipt, Error> {
        check_origin(origin)?;
        let _turn = self.turn.lock().await;
        let id = operation.request().id;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if let Some(existing) = find(&mut tx, origin, id).await? {
            if existing.operation.hash() != operation.hash() {
                return Err(Error::ChangedPayload);
            }
            tx.commit().await?;
            return Ok(existing);
        }
        let outcome = Outcome::from(admission);
        let encoded =
            serde_json::to_string(&outcome).expect("outcome is serializable");
        self.fuse.take().map_err(Error::Storage)?;
        sqlx::query(
            "INSERT INTO client_receipts (host, principal, package, operation, digest, payload, outcome) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&origin.host)
        .bind(&origin.principal)
        .bind(origin.package.as_str())
        .bind(id.to_string())
        .bind(operation.hash().as_slice())
        .bind(operation.bytes())
        .bind(encoded)
        .execute(&mut *tx)
        .await?;
        self.fuse.take().map_err(Error::Storage)?;
        tx.commit().await?;
        Ok(Receipt {
            operation: operation.clone(),
            outcome,
        })
    }

    /// Native storage primitive. Callers still check current project access.
    pub async fn client_receipt(
        &self,
        origin: &Caller,
        id: OperationId,
    ) -> Result<Option<Receipt>, Error> {
        check_origin(origin)?;
        let mut conn = self.pool.acquire().await?;
        find(&mut conn, origin, id).await
    }
}

fn check_origin(origin: &Caller) -> Result<(), Error> {
    if [&origin.host, &origin.principal]
        .into_iter()
        .map(String::as_str)
        .chain([origin.package.as_str()])
        .any(|part| part.is_empty() || part.chars().any(char::is_control))
    {
        Err(Error::InvalidOrigin)
    } else {
        Ok(())
    }
}

async fn find(
    conn: &mut SqliteConnection,
    origin: &Caller,
    id: OperationId,
) -> Result<Option<Receipt>, Error> {
    sqlx::query(
        "SELECT digest, payload, outcome FROM client_receipts \
         WHERE host = ? AND principal = ? AND package = ? AND operation = ?",
    )
    .bind(&origin.host)
    .bind(&origin.principal)
    .bind(origin.package.as_str())
    .bind(id.to_string())
    .fetch_optional(conn)
    .await?
    .map(|row| read(row, id))
    .transpose()
}

fn read(row: SqliteRow, id: OperationId) -> Result<Receipt, Error> {
    let digest: Vec<u8> = row.try_get(0)?;
    let payload: Vec<u8> = row.try_get(1)?;
    let outcome: String = row.try_get(2)?;
    let operation = Frozen::decode(&payload).map_err(|error| {
        Error::Storage(format!("stored client request: {error}"))
    })?;
    if digest != operation.hash()
        || operation.request().id != id
        || operation.bytes() != payload
    {
        return Err(Error::Storage(
            "stored client receipt does not match its request".to_owned(),
        ));
    }
    let outcome = heiko_ui_client::decode_json(&outcome).map_err(|error| {
        Error::Storage(format!("stored client outcome: {error}"))
    })?;
    Ok(Receipt { operation, outcome })
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, sync::Arc};

    use heiko_ui_client::{
        PackageId,
        RecordId,
        RecordRef,
        Revision,
        activation::Proposal,
        contract::ServiceContract,
        imports::ServiceImport,
        operation::SubmittedFields,
        read::QueryScope,
        resolve::{PublishedService, Resolution, resolve},
    };
    use serde_json::json;

    use super::*;
    use crate::store::Fuse;

    fn caller(principal: &str) -> Caller {
        Caller {
            host: "desk".to_owned(),
            principal: principal.to_owned(),
            package: PackageId::new("layout"),
        }
    }

    fn operation(id: OperationId, project: &str, done: bool) -> Frozen {
        let contract = ServiceContract::parse_json(
            r#"{"tasks":{"version":1,"scope":"project","row":{"done":"boolean"},"commands":{"finish":{"target":"row","returns":"row"}}}}"#,
        ).unwrap();
        let provider = PackageId::new("tracker");
        let service = "tracker.tasks".to_owned();
        let version = contract.0["tasks"].version;
        let Resolution::Available(resolved) = resolve(
            &PackageId::new("layout"),
            &[],
            &[PublishedService {
                provider: provider.clone(),
                name: service.clone(),
                schema: contract.0["tasks"].clone(),
            }],
            &BTreeMap::new(),
            [(
                "tasks".to_owned(),
                ServiceImport {
                    service: service.clone(),
                    version,
                    queries: [].into(),
                    commands: ["finish".to_owned()].into(),
                    optional: false,
                },
            )],
            &BTreeMap::new(),
        )
        .unwrap()
        .remove("tasks")
        .unwrap() else {
            panic!("fixture pin")
        };
        let proposal = Proposal {
            scope: QueryScope {
                host: "desk".to_owned(),
                principal: "ignored".to_owned(),
                provider,
                service,
                project: project.to_owned(),
                version,
                query: "list".to_owned(),
                arguments: BTreeMap::new(),
            },
            pin: resolved.public.clone(),
            command: "finish".to_owned(),
            record: RecordRef {
                id: RecordId::new("a"),
                revision: Revision::new("v1"),
            },
            arguments: [("done".to_owned(), json!(done))].into(),
        };
        Frozen::submit(id, &proposal, &SubmittedFields::new()).unwrap()
    }

    #[tokio::test]
    async fn client_receipt_store_keeps_origins_separate_and_rejects_id_reuse()
    {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plugin.db");
        let kv = Kv::open(&path, Fuse::never()).await.unwrap();
        let id = OperationId::new();
        let first = operation(id, "garden", true);
        let second = operation(id, "office", true);
        let alice = caller("alice");
        let bob = caller("bob");
        let (accepted, denied) = tokio::join!(
            kv.reserve_client_operation(&alice, &first, Admission::Accept),
            kv.reserve_client_operation(&bob, &second, Admission::Denied),
        );
        let accepted = accepted.unwrap();
        let denied = denied.unwrap();
        assert_eq!(accepted.outcome, Outcome::Accepted);
        assert_eq!(denied.outcome, Outcome::Denied);
        for wrong in [second.clone(), operation(id, "garden", false)] {
            assert_eq!(
                kv.reserve_client_operation(&alice, &wrong, Admission::Accept)
                    .await,
                Err(Error::ChangedPayload)
            );
        }
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM client_receipts")
                .fetch_one(&kv.pool)
                .await
                .unwrap();
        assert_eq!(count, 2);
        drop(kv);

        let reopened = Kv::open(&path, Fuse::after(0)).await.unwrap();
        assert_eq!(
            reopened.client_receipt(&alice, id).await.unwrap(),
            Some(accepted.clone())
        );
        assert_eq!(
            reopened.client_receipt(&bob, id).await.unwrap(),
            Some(denied.clone())
        );
        assert_eq!(
            reopened
                .client_receipt(&caller("mallory"), id)
                .await
                .unwrap(),
            None
        );
        assert_eq!(
            reopened
                .reserve_client_operation(&alice, &first, Admission::Denied)
                .await
                .unwrap(),
            accepted
        );
        assert_eq!(
            reopened
                .reserve_client_operation(&bob, &second, Admission::Accept)
                .await
                .unwrap(),
            denied
        );
    }

    #[tokio::test]
    async fn client_receipt_store_fences_every_reservation_boundary_and_hides_data()
     {
        for cut in 0..=2 {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("plugin.db");
            let id = OperationId::new();
            let command = operation(id, "garden", true);
            let origin = caller("alice");
            let kv = Kv::open(&path, Fuse::after(cut)).await.unwrap();
            assert_eq!(
                kv.reserve_client_operation(
                    &origin,
                    &command,
                    Admission::Accept
                )
                .await
                .is_ok(),
                cut == 2,
            );
            drop(kv);

            let reopened =
                Arc::new(Kv::open(&path, Fuse::never()).await.unwrap());
            let recovered = reopened.client_receipt(&origin, id).await.unwrap();
            assert_eq!(
                recovered.as_ref().map(|receipt| &receipt.outcome),
                (cut == 2).then_some(&Outcome::Accepted)
            );
            if let Some(receipt) = recovered {
                assert_eq!(receipt.operation, command);
            }
            let mut plugin = reopened.session().await;
            assert!(plugin.list("").await.unwrap().is_empty());
            let crafted = format!("client_receipts\0desk\0alice\0layout\0{id}");
            assert_eq!(plugin.get(&crafted).await.unwrap(), None);
            plugin
                .try_put(&crafted, json!("ordinary plugin value"))
                .unwrap();
            plugin.commit().await.unwrap();
            let plugin = reopened.session().await;
            assert_eq!(
                plugin.list("").await.unwrap(),
                vec![(crafted, json!("ordinary plugin value"))]
            );
            drop(plugin);
            assert_eq!(
                reopened
                    .client_receipt(&origin, id)
                    .await
                    .unwrap()
                    .is_some(),
                cut == 2
            );
        }
    }
}

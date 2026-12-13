//! Protected command receipts in the same database as plugin records.

use std::{collections::BTreeMap, future::Future};

use futures_util::TryStreamExt;
use heiko_ui_client::{
    PackageId,
    operation::{Frozen, OperationId, Outcome, Resource},
};
use heiko_ui_client_luau::record_transaction::{REVISION_KEY, Store};
use serde_json::Value;
use sqlx::{Row, SqliteConnection, sqlite::SqliteRow};

use super::{Kv, decode, next_prefix, validate_put, write};
use crate::registry::client_authority::Caller;

mod retention;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub operation: Frozen,
    pub outcome: Outcome,
    pub(crate) provider_digest: Option<String>,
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
    Busy,
    Storage(String),
}

impl From<sqlx::Error> for Error {
    fn from(error: sqlx::Error) -> Self {
        let sqlite_busy = error
            .as_database_error()
            .and_then(|error| error.code())
            .and_then(|code| code.parse::<u32>().ok())
            .is_some_and(|code| matches!(code & 0xff, 5 | 6));
        if sqlite_busy {
            Self::Busy
        } else {
            Self::Storage(error.to_string())
        }
    }
}

pub(super) async fn create(pool: &sqlx::SqlitePool) -> Result<(), String> {
    let mut tx = pool
        .begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(|error| error.to_string())?;
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS client_receipts (\
          host TEXT NOT NULL, principal TEXT NOT NULL, package TEXT NOT NULL, \
          operation TEXT NOT NULL, digest BLOB NOT NULL CHECK (length(digest) = 32), \
          payload BLOB NOT NULL, outcome TEXT NOT NULL, provider_digest TEXT, \
          finished INTEGER NOT NULL DEFAULT 0, \
          PRIMARY KEY(host, principal, package, operation)) WITHOUT ROWID",
    )
    .execute(&mut *tx)
    .await
    .map_err(|error| error.to_string())?;
    let has_digest: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('client_receipts') WHERE name = 'provider_digest')",
    ).fetch_one(&mut *tx).await.map_err(|error| error.to_string())?;
    if !has_digest {
        sqlx::query(
            "ALTER TABLE client_receipts ADD COLUMN provider_digest TEXT",
        )
        .execute(&mut *tx)
        .await
        .map_err(|error| error.to_string())?;
    }
    let has_finished: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('client_receipts') WHERE name = 'finished')",
    ).fetch_one(&mut *tx).await.map_err(|error| error.to_string())?;
    if !has_finished {
        sqlx::query(
            "ALTER TABLE client_receipts ADD COLUMN finished INTEGER NOT NULL DEFAULT 0",
        )
        .execute(&mut *tx)
        .await
        .map_err(|error| error.to_string())?;
    }
    retention::create(&mut tx)
        .await
        .map_err(|error| error.to_string())?;
    tx.commit().await.map_err(|error| error.to_string())
}

impl Kv {
    /// Retrieves a bounded block of accepted commands without exposing their data.
    pub(crate) async fn unfinished_client_operations(
        &self,
        host: &str,
        installed_principal: &str,
        installed: bool,
    ) -> Result<Vec<(Caller, OperationId)>, Error> {
        let pending = sqlx::query_as::<_, (String, String, String)>(
            "SELECT principal, package, operation FROM client_receipts \
             WHERE host = ? AND finished = 0 AND outcome = ? AND (principal = ?) = ? \
             ORDER BY principal, package, operation LIMIT 64",
        )
        .bind(host)
        .bind(
            serde_json::to_string(&Outcome::Accepted)
                .expect("serializable outcome"),
        )
        .bind(installed_principal)
        .bind(installed)
        .fetch_all(&self.pool)
        .await?;
        pending
            .into_iter()
            .map(|(principal, package, operation)| {
                let id = operation.parse().map_err(|_| {
                    Error::Storage("invalid stored operation ID".to_owned())
                })?;
                Ok((
                    Caller {
                        host: host.to_owned(),
                        principal,
                        package: PackageId::new(package),
                    },
                    id,
                ))
            })
            .collect()
    }

    /// A recovery hint. The authoritative terminal receipt lives with the row.
    pub(crate) async fn mark_client_operation_finished(
        &self,
        origin: &Caller,
        id: OperationId,
    ) -> Result<(), Error> {
        sqlx::query(
            "UPDATE client_receipts SET finished = 1 \
             WHERE host = ? AND principal = ? AND package = ? AND operation = ? AND finished = 0",
        )
        .bind(&origin.host)
        .bind(&origin.principal)
        .bind(origin.package.as_str())
        .bind(id.to_string())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Returns acceptance only after the receipt's transaction has committed.
    /// An authenticated origin may supply its same immutable operation again.
    pub async fn reserve_client_operation(
        &self,
        origin: &Caller,
        operation: &Frozen,
        admission: Admission,
    ) -> Result<Receipt, Error> {
        self.reserve_pinned_operation(origin, operation, admission, None)
            .await
    }

    pub(crate) async fn reserve_pinned_operation(
        &self,
        origin: &Caller,
        operation: &Frozen,
        admission: Admission,
        provider_digest: Option<String>,
    ) -> Result<Receipt, Error> {
        check_origin(origin)?;
        let _turn = self.turn.lock().await;
        let id = operation.request().id;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        if retention::retired(&mut tx, origin, id, operation.hash()).await? {
            tx.commit().await?;
            return Ok(Receipt {
                operation: operation.clone(),
                outcome: Outcome::NeedsReview,
                provider_digest: None,
            });
        }
        if let Some(existing) = find(&mut tx, origin, id).await? {
            if existing.operation.hash() != operation.hash() {
                return Err(Error::ChangedPayload);
            }
            tx.commit().await?;
            return Ok(existing);
        }
        let receipt = Receipt {
            operation: operation.clone(),
            outcome: admission.into(),
            provider_digest,
        };
        self.fuse.take().map_err(Error::Storage)?;
        insert(&mut tx, origin, &receipt).await?;
        self.fuse.take().map_err(Error::Storage)?;
        tx.commit().await?;
        Ok(receipt)
    }

    /// Atomically stores one terminal result and its optional domain mutation.
    /// `index` was read from the authenticated host's operation index.
    pub(crate) async fn complete_client_operation(
        &self,
        origin: &Caller,
        index: &Receipt,
        execute: impl AsyncFnOnce(&mut ReadRecord<'_>) -> Result<Completion, Error>,
    ) -> Result<Outcome, Error> {
        self.complete_attempt(origin, index, false, execute).await
    }

    /// Tries one complete provider transaction on a deferred SQLite snapshot.
    pub(crate) async fn complete_client_transaction(
        &self,
        origin: &Caller,
        index: &Receipt,
        execute: impl AsyncFnOnce(&mut ReadRecord<'_>) -> Result<Completion, Error>,
    ) -> Result<Outcome, Error> {
        self.complete_attempt(origin, index, true, execute).await
    }

    async fn complete_attempt(
        &self,
        origin: &Caller,
        index: &Receipt,
        deferred: bool,
        execute: impl AsyncFnOnce(&mut ReadRecord<'_>) -> Result<Completion, Error>,
    ) -> Result<Outcome, Error> {
        check_origin(origin)?;
        let turn = self.turn.lock().await;
        let mut tx = if deferred {
            self.pool.begin().await?
        } else {
            self.pool.begin_with("BEGIN IMMEDIATE").await?
        };
        if retention::retired(
            &mut tx,
            origin,
            index.operation.request().id,
            index.operation.hash(),
        )
        .await?
        {
            tx.commit().await?;
            return Ok(Outcome::NeedsReview);
        }
        if let Some(existing) =
            find(&mut tx, origin, index.operation.request().id).await?
        {
            if existing.operation.hash() != index.operation.hash() {
                return Err(Error::ChangedPayload);
            }
            tx.commit().await?;
            return Ok(existing.outcome);
        }
        let (outcome, changed_key) = match execute(&mut ReadRecord(&mut tx))
            .await?
        {
            Completion::Applied {
                resource,
                key,
                row,
                revision,
            } => {
                let revision = revision.map(Value::from);
                if validate_put(&key, &row).is_ok()
                    && revision.as_ref().is_none_or(|value| {
                        validate_put(REVISION_KEY, value).is_ok()
                    })
                {
                    self.fuse.take().map_err(Error::Storage)?;
                    write(&mut tx, &key, Some(&row)).await?;
                    if let Some(revision) = &revision {
                        self.fuse.take().map_err(Error::Storage)?;
                        write(&mut tx, REVISION_KEY, Some(revision)).await?;
                    }
                    (Outcome::Applied { resource }, Some(key))
                } else {
                    (Outcome::Invalid, None)
                }
            }
            Completion::Refused(
                outcome @ (Outcome::Invalid
                | Outcome::Denied
                | Outcome::Conflict { .. }
                | Outcome::Unsupported
                | Outcome::NeedsReview),
            ) => (outcome, None),
            Completion::Refused(_) => {
                return Err(Error::Storage(
                    "expected a terminal refusal".to_owned(),
                ));
            }
        };
        let result = Receipt {
            outcome: outcome.clone(),
            ..index.clone()
        };
        self.fuse.take().map_err(Error::Storage)?;
        insert(&mut tx, origin, &result).await?;
        self.fuse.take().map_err(Error::Storage)?;
        tx.commit().await?;
        drop(turn);
        if let Some(key) = changed_key.as_deref() {
            self.did_write(std::iter::once(key));
        }
        Ok(outcome)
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

/// A competing writer may advance the snapshot before a deferred write.
/// Each attempt starts a fresh transaction and rebuilds its provider VM.
pub(crate) async fn retry_client_transaction<
    F: Future<Output = Result<Outcome, Error>>,
>(
    mut execute: impl FnMut() -> F,
) -> Result<Outcome, Error> {
    for _ in 0..8 {
        match execute().await {
            Err(Error::Busy) => tokio::task::yield_now().await,
            result => return result,
        }
    }
    Err(Error::Busy)
}

pub(crate) struct ReadRecord<'a>(&'a mut SqliteConnection);

impl ReadRecord<'_> {
    pub(crate) async fn get(
        &mut self,
        key: &str,
    ) -> Result<Option<Value>, Error> {
        let row: Option<String> =
            sqlx::query_scalar("SELECT value FROM kv WHERE key = ?")
                .bind(key)
                .fetch_optional(&mut *self.0)
                .await?;
        row.map(|row| decode(&row).map_err(Error::Storage))
            .transpose()
    }

    pub(crate) async fn records(
        &mut self,
        prefix: String,
        target: String,
    ) -> Result<Option<Store>, Error> {
        const MAX_ROWS: usize = 1_000;
        const MAX_BYTES: usize = 1024 * 1024;
        let upper = next_prefix(&prefix)
            .expect("a valid records prefix ends in a slash");
        let revision = self.get(REVISION_KEY).await?;
        let mut rows = BTreeMap::new();
        let mut bytes = 0;
        let mut results = sqlx::query_as::<_, (String, String)>(
            "SELECT key, value FROM kv WHERE key >= ? AND key < ? ORDER BY key LIMIT ?",
        )
        .bind(&prefix)
        .bind(upper)
        .bind((MAX_ROWS + 1) as i64)
        .fetch(&mut *self.0);
        while let Some((key, value)) = results.try_next().await? {
            bytes += key.len() + value.len();
            if rows.len() == MAX_ROWS || bytes > MAX_BYTES {
                return Ok(None);
            }
            rows.insert(key, decode(&value).map_err(Error::Storage)?);
        }
        drop(results);
        Ok(Some(Store {
            prefix,
            target,
            rows,
            revision,
            now: heiko_clock::Clock::now(&heiko_clock::SystemClock),
        }))
    }
}

pub(crate) enum Completion {
    Applied {
        resource: Resource,
        key: String,
        row: Value,
        revision: Option<u64>,
    },
    Refused(Outcome),
}

async fn insert(
    conn: &mut SqliteConnection,
    origin: &Caller,
    receipt: &Receipt,
) -> Result<(), Error> {
    let outcome = serde_json::to_string(&receipt.outcome)
        .expect("outcome is serializable");
    sqlx::query(
        "INSERT INTO client_receipts (host, principal, package, operation, digest, payload, outcome, provider_digest) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&origin.host)
    .bind(&origin.principal)
    .bind(origin.package.as_str())
    .bind(receipt.operation.request().id.to_string())
    .bind(receipt.operation.hash().as_slice())
    .bind(receipt.operation.bytes())
    .bind(outcome)
    .bind(&receipt.provider_digest)
    .execute(conn)
    .await?;
    Ok(())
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
        "SELECT digest, payload, outcome, provider_digest FROM client_receipts \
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
    let provider_digest = row.try_get(3)?;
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
    Ok(Receipt {
        operation,
        outcome,
        provider_digest,
    })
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
            r#"{"tasks":{"version":1,"scope":"project","row":{"done":"boolean"},"commands":{"finish":{"target":"row","returns":"row","arguments":{"done":"boolean"}}}}}"#,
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

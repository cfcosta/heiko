//! Durable admission for effects that cannot share the receipt transaction.

use std::sync::Arc;

use heiko_ai::files::AccountLock;
use heiko_ui_client::{
    PackageId,
    operation::{
        OperationId,
        create::{Frozen, RepositoryRef},
    },
};
use heiko_ui_plugin::client_services::Origin;
use serde::{Deserialize, Serialize};
use sqlx::{Row, sqlite::SqliteRow};
use uuid::Uuid;

use super::Kv;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    ChangedPayload,
    InvalidOrigin,
    Busy,
    Storage(String),
}

impl From<sqlx::Error> for Error {
    fn from(error: sqlx::Error) -> Self {
        Self::Storage(error.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum Resolution {
    Applied { repository: RepositoryRef },
    Rejected,
    NeedsReview,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Reserved,
    Started,
    Finished(Resolution),
}

pub struct Receipt {
    pub operation: Frozen,
    pub provider_revision: String,
    pub state: State,
}

/// Only the ledger issues a lease. Both dispatch and reconciliation must
/// finalize the exact started record they observed.
pub struct Started {
    origin: Origin,
    id: OperationId,
    lease: String,
    digest: [u8; 32],
}

pub struct Ledger {
    store: Arc<Kv>,
    boot: Uuid,
    _lock: Option<AccountLock>,
}

impl Ledger {
    pub async fn open(
        store: Arc<Kv>,
        lock: Option<AccountLock>,
    ) -> Result<Self, Error> {
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS client_effects (
                host TEXT NOT NULL, principal TEXT NOT NULL, package TEXT NOT NULL,
                operation TEXT NOT NULL, digest BLOB NOT NULL CHECK (length(digest) = 32),
                payload BLOB NOT NULL, provider_revision TEXT NOT NULL,
                started TEXT, owner TEXT NOT NULL, result TEXT,
                PRIMARY KEY(host, principal, package, operation)
            ) WITHOUT ROWID",
        )
        .execute(&store.pool)
        .await?;
        sqlx::query(
            "CREATE INDEX IF NOT EXISTS client_effects_recovery
             ON client_effects(host, operation) WHERE result IS NULL",
        )
        .execute(&store.pool)
        .await?;
        Ok(Self {
            store,
            boot: Uuid::new_v4(),
            _lock: lock,
        })
    }

    pub async fn reserve(
        &self,
        origin: &Origin,
        operation: &Frozen,
        provider_revision: &str,
    ) -> Result<Receipt, Error> {
        validate_origin(origin)?;
        let id = operation.request().id;
        let mut tx = self.store.pool.begin_with("BEGIN IMMEDIATE").await?;
        sqlx::query(
            "INSERT INTO client_effects
                (host, principal, package, operation, digest, payload, provider_revision, owner)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(host, principal, package, operation) DO NOTHING",
        )
        .bind(&origin.host)
        .bind(&origin.principal)
        .bind(origin.package.as_str())
        .bind(id.to_string())
        .bind(operation.hash().as_slice())
        .bind(operation.bytes())
        .bind(provider_revision)
        .bind(self.boot.to_string())
        .execute(&mut *tx)
        .await?;
        let row = sqlx::query(
            "SELECT digest, payload, provider_revision, started, result FROM client_effects
             WHERE host = ? AND principal = ? AND package = ? AND operation = ?",
        )
        .bind(&origin.host)
        .bind(&origin.principal)
        .bind(origin.package.as_str())
        .bind(id.to_string())
        .fetch_one(&mut *tx)
        .await?;
        let receipt = receipt(&row, id)?;
        if operation != &receipt.operation
            || provider_revision != receipt.provider_revision
        {
            return Err(Error::ChangedPayload);
        }
        tx.commit().await?;
        Ok(receipt)
    }

    pub async fn read(
        &self,
        origin: &Origin,
        id: OperationId,
    ) -> Result<Option<Receipt>, Error> {
        validate_origin(origin)?;
        let row = sqlx::query(
            "SELECT digest, payload, provider_revision, started, result FROM client_effects
             WHERE host = ? AND principal = ? AND package = ? AND operation = ?",
        )
        .bind(&origin.host)
        .bind(&origin.principal)
        .bind(origin.package.as_str())
        .bind(id.to_string())
        .fetch_optional(&self.store.pool)
        .await?;
        row.as_ref().map(|row| receipt(row, id)).transpose()
    }

    pub async fn start(
        &self,
        origin: &Origin,
        operation: &Frozen,
    ) -> Result<Option<Started>, Error> {
        let id = operation.request().id;
        let lease = Uuid::new_v4().to_string();
        let digest = operation.hash();
        let started = sqlx::query(
            "UPDATE client_effects SET started = ?
             WHERE host = ? AND principal = ? AND package = ? AND operation = ?
               AND digest = ? AND started IS NULL AND result IS NULL AND owner = ?",
        )
        .bind(&lease)
        .bind(&origin.host)
        .bind(&origin.principal)
        .bind(origin.package.as_str())
        .bind(id.to_string())
        .bind(digest.as_slice())
        .bind(self.boot.to_string())
        .execute(&self.store.pool)
        .await?
        .rows_affected();
        Ok((started == 1).then(|| Started {
            origin: origin.clone(),
            id,
            lease,
            digest,
        }))
    }

    pub async fn reject_reserved(
        &self,
        origin: &Origin,
        request: &Frozen,
    ) -> Result<(), Error> {
        sqlx::query(
            "UPDATE client_effects SET result = ?
             WHERE host = ? AND principal = ? AND package = ? AND operation = ? AND digest = ?
             AND started IS NULL AND result IS NULL",
        )
        .bind(encode_result(&Resolution::Rejected))
        .bind(&origin.host)
        .bind(&origin.principal)
        .bind(origin.package.as_str())
        .bind(request.request().id.to_string())
        .bind(request.hash().as_slice())
        .execute(&self.store.pool)
        .await?;
        Ok(())
    }

    pub async fn finish(
        &self,
        started: Started,
        resolution: &Resolution,
    ) -> Result<bool, Error> {
        let finished = sqlx::query(
            "UPDATE client_effects SET result = ?
             WHERE host = ? AND principal = ? AND package = ? AND operation = ? AND digest = ?
             AND started = ? AND result IS NULL",
        )
        .bind(encode_result(resolution))
        .bind(&started.origin.host)
        .bind(&started.origin.principal)
        .bind(started.origin.package.as_str())
        .bind(started.id.to_string())
        .bind(started.digest.as_slice())
        .bind(&started.lease)
        .execute(&self.store.pool)
        .await?
        .rows_affected();
        Ok(finished == 1)
    }

    pub async fn recoverable(
        &self,
        host: &str,
    ) -> Result<Vec<(Origin, Receipt, Option<Started>)>, Error> {
        let rows = sqlx::query(
            "SELECT principal, package, operation, digest, payload, provider_revision, started, result
             FROM client_effects WHERE host = ? AND owner != ? AND result IS NULL
             ORDER BY operation LIMIT 64",
        )
        .bind(host)
        .bind(self.boot.to_string())
        .fetch_all(&self.store.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                let origin = Origin {
                    host: host.to_owned(),
                    principal: row.get("principal"),
                    package: PackageId::new(
                        row.try_get::<String, _>("package")?,
                    ),
                };
                let id = row
                    .try_get::<String, _>("operation")?
                    .parse()
                    .map_err(|_| invalid("invalid stored effect ID"))?;
                let receipt = receipt(&row, id)?;
                let lease =
                    row.try_get::<Option<String>, _>("started")?.map(|lease| {
                        Started {
                            origin: origin.clone(),
                            id,
                            lease,
                            digest: receipt.operation.hash(),
                        }
                    });
                Ok((origin, receipt, lease))
            })
            .collect()
    }
}

fn validate_origin(origin: &Origin) -> Result<(), Error> {
    if [
        origin.host.as_str(),
        origin.principal.as_str(),
        origin.package.as_str(),
    ]
    .iter()
    .any(|field| field.is_empty())
    {
        Err(Error::InvalidOrigin)
    } else {
        Ok(())
    }
}

fn receipt(row: &SqliteRow, id: OperationId) -> Result<Receipt, Error> {
    let bytes: Vec<u8> = row.try_get("payload")?;
    let operation = Frozen::decode(&bytes)
        .map_err(|_| invalid("invalid stored effect payload"))?;
    let digest: Vec<u8> = row.try_get("digest")?;
    if operation.request().id != id
        || operation.hash().as_slice() != digest
        || operation.bytes() != bytes
    {
        return Err(invalid("stored effect identity changed"));
    }
    let result: Option<String> = row.try_get("result")?;
    let started: Option<String> = row.try_get("started")?;
    let state = match result {
        Some(encoded) => State::Finished(
            serde_json::from_str(&encoded)
                .map_err(|_| invalid("invalid stored effect result"))?,
        ),
        None if started.is_some() => State::Started,
        None => State::Reserved,
    };
    Ok(Receipt {
        operation,
        provider_revision: row.try_get("provider_revision")?,
        state,
    })
}

fn encode_result(resolution: &Resolution) -> String {
    serde_json::to_string(resolution).expect("serializable effect result")
}

fn invalid(message: &str) -> Error {
    Error::Storage(message.to_owned())
}

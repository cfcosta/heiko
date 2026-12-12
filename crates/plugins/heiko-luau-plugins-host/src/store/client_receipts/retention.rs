//! The terminal detail can age out while the replay guard remains permanent.

use heiko_ui_client::{
    PackageId,
    operation::{OperationId, Outcome},
};
use sqlx::{Row, SqliteConnection};

use super::{Error, Kv, Receipt, check_origin, find};
use crate::registry::client_authority::Caller;

pub(super) async fn create(
    conn: &mut SqliteConnection,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS client_retired (\
          host TEXT NOT NULL, principal TEXT NOT NULL, package TEXT NOT NULL, \
          operation TEXT NOT NULL, digest BLOB NOT NULL CHECK (length(digest) = 32), \
          PRIMARY KEY(host, principal, package, operation)) WITHOUT ROWID",
    ).execute(&mut *conn).await?;
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS client_consumption (\
          host TEXT NOT NULL, principal TEXT NOT NULL, package TEXT NOT NULL, \
          operation TEXT NOT NULL, digest BLOB NOT NULL CHECK (length(digest) = 32), \
          project TEXT NOT NULL, provider TEXT, expire INTEGER NOT NULL, \
          PRIMARY KEY(host, principal, package, operation)) WITHOUT ROWID",
    ).execute(&mut *conn).await?;
    sqlx::query("CREATE INDEX IF NOT EXISTS client_consumption_expire ON client_consumption(expire)")
        .execute(conn).await?;
    Ok(())
}

pub(crate) struct ExpiringReceipt {
    pub origin: Caller,
    pub id: OperationId,
    pub digest: [u8; 32],
    pub project: String,
    /// The index holds terminal admission refusals directly. For an
    /// executed command the authoritative terminal detail is in this store.
    pub provider: Option<String>,
}

pub(super) async fn retired(
    conn: &mut SqliteConnection,
    origin: &Caller,
    id: OperationId,
    digest: [u8; 32],
) -> Result<bool, Error> {
    let found: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT digest FROM client_retired WHERE host = ? AND principal = ? AND package = ? AND operation = ?",
    )
    .bind(&origin.host)
    .bind(&origin.principal)
    .bind(origin.package.as_str())
    .bind(id.to_string())
    .fetch_optional(conn)
    .await?;
    match found {
        Some(bytes) if bytes != digest => Err(Error::ChangedPayload),
        Some(_) => Ok(true),
        None => Ok(false),
    }
}

impl Kv {
    pub(crate) async fn start_receipt_retention(
        &self,
        origin: &Caller,
        entry: &Receipt,
        expires: i64,
    ) -> Result<bool, Error> {
        check_origin(origin)?;
        let _turn = self.turn.lock().await;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let request = entry.operation.request();
        let digest = entry.operation.hash();
        let Some(still_kept) = find(&mut tx, origin, request.id).await? else {
            return Ok(false);
        };
        if still_kept.operation.hash() != digest {
            return Err(Error::ChangedPayload);
        }
        let provider = (entry.outcome == Outcome::Accepted)
            .then(|| request.pin.provider.as_str());
        sqlx::query(
            "INSERT INTO client_consumption \
             (host, principal, package, operation, digest, project, provider, expire) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(host, principal, package, operation) DO NOTHING",
        )
        .bind(&origin.host)
        .bind(&origin.principal)
        .bind(origin.package.as_str())
        .bind(request.id.to_string())
        .bind(digest.as_slice())
        .bind(&request.project)
        .bind(provider)
        .bind(expires)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(true)
    }

    pub(crate) async fn expired_client_receipts(
        &self,
        now: i64,
    ) -> Result<Vec<ExpiringReceipt>, Error> {
        let rows = sqlx::query(
            "SELECT host, principal, package, operation, digest, project, provider \
             FROM client_consumption WHERE expire <= ? ORDER BY expire LIMIT 128",
        )
        .bind(now)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|row| {
                let operation: String = row.try_get(3)?;
                let id = operation.parse().map_err(|_| {
                    Error::Storage("invalid expiry operation ID".to_owned())
                })?;
                let digest: Vec<u8> = row.try_get(4)?;
                Ok(ExpiringReceipt {
                    origin: Caller {
                        host: row.try_get(0)?,
                        principal: row.try_get(1)?,
                        package: PackageId::new(row.try_get::<String, _>(2)?),
                    },
                    id,
                    digest: digest.try_into().map_err(|_| {
                        Error::Storage("invalid expiry digest".to_owned())
                    })?,
                    project: row.try_get(5)?,
                    provider: row.try_get(6)?,
                })
            })
            .collect()
    }

    /// Replaces one retained receipt with a replay guard in a single store
    /// transaction. When called on the index, retirement has already
    /// reached the domain store.
    pub(crate) async fn compact_client_receipt(
        &self,
        due: &ExpiringReceipt,
        index: bool,
    ) -> Result<(), Error> {
        let _turn = self.turn.lock().await;
        let mut tx = self.pool.begin_with("BEGIN IMMEDIATE").await?;
        let origin = &due.origin;
        if !retired(&mut tx, origin, due.id, due.digest).await? {
            let Some(entry) = find(&mut tx, origin, due.id).await? else {
                return Err(Error::Storage(
                    "terminal receipt disappeared before retirement".to_owned(),
                ));
            };
            if entry.operation.hash() != due.digest {
                return Err(Error::ChangedPayload);
            }
            if entry.outcome == Outcome::Accepted && !index {
                return Err(Error::Storage(
                    "cannot retire an unfinished operation".to_owned(),
                ));
            }
            sqlx::query(
                "INSERT INTO client_retired (host, principal, package, operation, digest) VALUES (?, ?, ?, ?, ?)",
            )
            .bind(&origin.host)
            .bind(&origin.principal)
            .bind(origin.package.as_str())
            .bind(due.id.to_string())
            .bind(due.digest.as_slice())
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "DELETE FROM client_receipts WHERE host = ? AND principal = ? AND package = ? AND operation = ?",
            )
            .bind(&origin.host)
            .bind(&origin.principal)
            .bind(origin.package.as_str())
            .bind(due.id.to_string())
            .execute(&mut *tx)
            .await?;
        }
        if index {
            sqlx::query(
                "DELETE FROM client_consumption WHERE host = ? AND principal = ? AND package = ? AND operation = ?",
            )
            .bind(&origin.host)
            .bind(&origin.principal)
            .bind(origin.package.as_str())
            .bind(due.id.to_string())
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

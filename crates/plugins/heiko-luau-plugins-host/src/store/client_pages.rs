//! Indexed pages read one revision while the caller holds its store turn.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use heiko_ui_client::{Revision, read::Cursor};
use hmac::{Hmac, KeyInit, Mac};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{AssertSqlSafe, Row, SqliteConnection, sqlite::SqliteRow};

use super::{Session, decode, next_prefix};

pub(crate) enum Error {
    Storage(String),
    RefreshRequired,
}

impl From<sqlx::Error> for Error {
    fn from(error: sqlx::Error) -> Self {
        Self::Storage(error.to_string())
    }
}

pub(crate) struct Request<'a> {
    pub prefix: &'a str,
    pub sort_by: &'a str,
    pub filter: Option<(&'a str, &'a str)>,
    pub limit: usize,
    /// The canonical public query scope plus its current provider and grant.
    pub context: &'a [u8],
    pub cursor: Option<&'a Cursor>,
}

pub(crate) struct Rows {
    pub revision: Revision,
    pub values: Vec<(String, Value)>,
    pub next: Option<String>,
}

struct Index {
    sort: String,
    order: String,
    name: String,
    range: String,
    filter: Option<String>,
}

fn expression(field: &str) -> String {
    let field = field.replace('"', "\\\"").replace('\'', "''");
    format!("COALESCE(CAST(json_extract(value, '$.\"{field}\"') AS TEXT), '')")
}

impl Index {
    fn new(request: &Request<'_>) -> Self {
        let sort = expression(request.sort_by);
        let filter = request.filter.map(|(field, _)| expression(field));
        let order = format!("{sort}, key");
        let prefix = request.prefix;
        // A prefix range on key can displace the cursor's key bound in the
        // tie seek. This predicate limits index membership independently.
        let range = format!(
            "substr(key, 1, {}) = '{}'",
            prefix.chars().count(),
            prefix.replace('\'', "''")
        );
        let address = serde_json::to_vec(&(&filter, &order, &range))
            .expect("strings encode as JSON");
        let hash = URL_SAFE_NO_PAD.encode(Sha256::digest(address));
        let name = format!("client_page_{hash}");
        Self {
            sort,
            order,
            name,
            range,
            filter,
        }
    }

    async fn create(&self, conn: &mut SqliteConnection) -> Result<(), Error> {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'index' AND name = ?)",
        )
        .bind(&self.name)
        .fetch_one(&mut *conn)
        .await?;
        if exists {
            return Ok(());
        }
        let keys = match &self.filter {
            Some(filter) => format!("{filter}, {}", self.order),
            None => self.order.clone(),
        };
        sqlx::query(AssertSqlSafe(format!(
            "CREATE INDEX IF NOT EXISTS \"{}\" ON kv({keys}) WHERE {}",
            self.name, self.range,
        )))
        .execute(conn)
        .await?;
        Ok(())
    }

    async fn seek(
        &self,
        conn: &mut SqliteConnection,
        filter_value: Option<&str>,
        boundary: Option<(&str, &str)>,
        limit: usize,
    ) -> Result<Vec<SqliteRow>, Error> {
        let matching = self.filter.as_ref().map_or_else(
            || self.range.clone(),
            |filter| format!("{} AND {filter} = ?", self.range),
        );
        let select = format!(
            "SELECT key, value, {} FROM kv INDEXED BY \"{}\" WHERE {matching}",
            self.sort, self.name
        );
        let mut rows = Vec::new();
        // A separate seek within the tie makes the key part of the index search.
        // A row comparison using SQLite expression indexes can scan the tie.
        if let Some((sort, key)) = boundary {
            let sql = format!(
                "{select} AND {} = ? AND key > ? ORDER BY key LIMIT ?",
                self.sort
            );
            let mut query = sqlx::query(AssertSqlSafe(sql));
            if let Some(value) = filter_value {
                query = query.bind(value);
            }
            rows = query
                .bind(sort)
                .bind(key)
                .bind(limit as i64)
                .fetch_all(&mut *conn)
                .await?;
        }
        if rows.len() < limit {
            let ascending = boundary.map_or_else(String::new, |_| {
                format!(" AND {} > ?", self.sort)
            });
            let sql =
                format!("{select}{ascending} ORDER BY {} LIMIT ?", self.order);
            let mut query = sqlx::query(AssertSqlSafe(sql));
            if let Some(value) = filter_value {
                query = query.bind(value);
            }
            if let Some((sort, _)) = boundary {
                query = query.bind(sort);
            }
            rows.extend(
                query
                    .bind((limit - rows.len()) as i64)
                    .fetch_all(conn)
                    .await?,
            );
        }
        Ok(rows)
    }
}

impl Session {
    pub(crate) async fn client_page(
        &self,
        request: Request<'_>,
    ) -> Result<Rows, Error> {
        debug_assert!(self.written.is_empty());
        let mut tx = self.kv.pool.begin().await?;
        let state = revision_state(&mut tx, request.prefix).await?;
        let secret: Vec<u8> = state.get(1);
        let counter = Revision::new(state.get::<i64, _>(0).to_string());
        let snapshot = mac(&secret, &request, &counter, "", "")
            .finalize()
            .into_bytes();
        let revision = Revision::new(URL_SAFE_NO_PAD.encode(snapshot));
        let index = Index::new(&request);

        let boundary = if let Some(cursor) = request.cursor {
            if cursor.snapshot != revision
                || cursor.token.len() > 2 * super::MAX_KEY_BYTES
            {
                return Err(Error::RefreshRequired);
            }
            let bytes = URL_SAFE_NO_PAD
                .decode(&cursor.token)
                .map_err(|_| Error::RefreshRequired)?;
            let (signature, id) =
                bytes.split_at_checked(32).ok_or(Error::RefreshRequired)?;
            let id =
                std::str::from_utf8(id).map_err(|_| Error::RefreshRequired)?;
            let key = format!("{}{id}", request.prefix);
            let sort: String = sqlx::query_scalar(AssertSqlSafe(format!(
                "SELECT {} FROM kv WHERE key = ?",
                index.sort,
            )))
            .bind(&key)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(Error::RefreshRequired)?;
            mac(&secret, &request, &revision, &sort, &key)
                .verify_slice(signature)
                .map_err(|_| Error::RefreshRequired)?;
            Some((sort, key))
        } else {
            None
        };

        index.create(&mut tx).await?;
        let mut rows = index
            .seek(
                &mut tx,
                request.filter.map(|(_, value)| value),
                boundary
                    .as_ref()
                    .map(|(sort, key)| (sort.as_str(), key.as_str())),
                request.limit + 1,
            )
            .await?;
        let next = if rows.len() > request.limit {
            rows.pop();
            let last = rows.last().expect("nonzero page limit");
            let key: &str = last.get(0);
            let sort: &str = last.get(2);
            let signature = mac(&secret, &request, &revision, sort, key)
                .finalize()
                .into_bytes();
            let id = key
                .strip_prefix(request.prefix)
                .expect("indexed key prefix");
            let mut token = Vec::with_capacity(signature.len() + id.len());
            token.extend_from_slice(&signature);
            token.extend_from_slice(id.as_bytes());
            Some(URL_SAFE_NO_PAD.encode(token))
        } else {
            None
        };
        let values = rows
            .into_iter()
            .map(|row| {
                Ok((row.get(0), decode(row.get(1)).map_err(Error::Storage)?))
            })
            .collect::<Result<_, Error>>()?;
        tx.commit().await?;
        Ok(Rows {
            revision,
            values,
            next,
        })
    }
}

async fn revision_state(
    conn: &mut SqliteConnection,
    prefix: &str,
) -> Result<SqliteRow, Error> {
    let table_exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'client_page_revisions')",
    ).fetch_one(&mut *conn).await?;
    if !table_exists {
        for migration in [
            "CREATE TABLE IF NOT EXISTS client_page_revisions (
                prefix TEXT PRIMARY KEY, upper TEXT NOT NULL,
                revision INTEGER NOT NULL, secret BLOB NOT NULL
            )",
            "CREATE TRIGGER IF NOT EXISTS client_page_revisions_insert AFTER INSERT ON kv
             BEGIN UPDATE client_page_revisions SET revision = revision + 1
             WHERE NEW.key >= prefix AND NEW.key < upper; END",
            "CREATE TRIGGER IF NOT EXISTS client_page_revisions_update AFTER UPDATE ON kv
             BEGIN UPDATE client_page_revisions SET revision = revision + 1
             WHERE (NEW.key >= prefix AND NEW.key < upper) OR (OLD.key >= prefix AND OLD.key < upper); END",
            "CREATE TRIGGER IF NOT EXISTS client_page_revisions_delete AFTER DELETE ON kv
             BEGIN UPDATE client_page_revisions SET revision = revision + 1
             WHERE OLD.key >= prefix AND OLD.key < upper; END",
        ] {
            sqlx::query(migration).execute(&mut *conn).await?;
        }
    }
    let state = || {
        sqlx::query("SELECT revision, secret FROM client_page_revisions WHERE prefix = ?").bind(prefix)
    };
    if let Some(row) = state().fetch_optional(&mut *conn).await? {
        return Ok(row);
    }
    sqlx::query("INSERT OR IGNORE INTO client_page_revisions VALUES (?, ?, 0, randomblob(32))")
        .bind(prefix)
        .bind(next_prefix(prefix).expect("record prefix ends in /"))
        .execute(&mut *conn)
        .await?;
    Ok(state().fetch_one(&mut *conn).await?)
}

fn mac(
    secret: &[u8],
    request: &Request<'_>,
    revision: &Revision,
    sort: &str,
    key: &str,
) -> Hmac<Sha256> {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret).expect("any HMAC key length");
    for field in [
        request.context,
        revision.as_str().as_bytes(),
        sort.as_bytes(),
        key.as_bytes(),
    ] {
        mac.update(&(field.len() as u64).to_le_bytes());
        mac.update(field);
    }
    mac
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use super::*;
    use crate::store::{Fuse, Kv};

    #[tokio::test]
    async fn client_paged_query_seeks_across_large_ties_with_a_bounded_store_read()
     {
        let store = Kv::memory(Fuse::never()).await.unwrap();
        let mut conn = store.pool.acquire().await.unwrap();
        sqlx::query(
            "WITH RECURSIVE numbers(n) AS (
                VALUES (1) UNION ALL SELECT n+1 FROM numbers WHERE n < 20000
            )
            INSERT INTO kv
            SELECT printf('task/%06d', n),
                   json_object('rank', CASE WHEN n <= 10000 THEN 'same' ELSE 'z' END, 'kept', n % 2)
            FROM numbers",
        )
        .execute(&mut *conn)
        .await
        .unwrap();
        let request = Request {
            prefix: "task/",
            sort_by: "rank",
            filter: Some(("kept", "1")),
            limit: 4,
            context: &[],
            cursor: None,
        };
        let index = Index::new(&request);
        index.create(&mut conn).await.ok().unwrap();
        let opcodes = Arc::new(AtomicUsize::new(0));
        let measured = Arc::clone(&opcodes);
        conn.lock_handle()
            .await
            .unwrap()
            .set_progress_handler(1, move || {
                measured.fetch_add(1, Ordering::Relaxed);
                true
            });
        let rows = index
            .seek(&mut conn, Some("1"), Some(("same", "task/009995")), 5)
            .await
            .ok()
            .unwrap();
        let ids: Vec<&str> = rows.iter().map(|row| row.get(0)).collect();
        assert_eq!(
            ids,
            [
                "task/009997",
                "task/009999",
                "task/010001",
                "task/010003",
                "task/010005"
            ]
        );
        let measured = opcodes.load(Ordering::Relaxed);
        assert!(
            measured < 500,
            "bounded seek executed {measured} SQLite opcodes"
        );
    }
}

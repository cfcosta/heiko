//! A Luau plugin's own store (ADR 0048, the first seam): keys and JSON
//! values, one SQLite database per plugin and project, kept by the
//! host, apart from heiko's store. Luau sees it as `ctx.store`, never a
//! file or SQL.
//!
//! A hook works in a [`Session`]: hooks on one store take turns, what a
//! hook writes it reads back at once, and it all goes in one transaction
//! when the hook ends, or none of it when the hook fails. So a hook that
//! reads and then writes, as claiming an issue does, is one step.

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    str::FromStr,
    sync::{
        Arc,
        Mutex,
        RwLock,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};

use serde_json::Value;
use sqlx::{
    Row,
    sqlite::{
        SqliteConnectOptions,
        SqliteJournalMode,
        SqlitePool,
        SqlitePoolOptions,
        SqliteSynchronous,
    },
};
use tokio::sync::watch;

pub(crate) mod client_effects;
pub(crate) mod client_pages;
pub mod client_receipts;

/// Maximum bytes in a single KV key.
pub const MAX_KEY_BYTES: usize = 4 * 1024;

/// Maximum serialized JSON bytes in a single KV value.
pub const MAX_VALUE_BYTES: usize = 1024 * 1024;

/// Maximum rows returned by a single `store_list` prefix scan.
pub const MAX_LIST_ROWS: usize = 10_000;

/// Maximum keys requested in a single `store_get_many` call.
pub const MAX_GET_MANY_KEYS: usize = 1_024;

/// Maximum hits returned by a single `store_search` call.
pub const MAX_SEARCH_LIMIT: usize = 500;

/// Options for [`Session::list_range`].
#[derive(Debug, Clone, Default)]
pub struct ListOpts<'a> {
    pub from: Option<&'a str>,
    pub to: Option<&'a str>,
    pub limit: Option<usize>,
    pub reverse: bool,
}

/// Maximum open SQLite KV pools cached in [`Stores`].
const MAX_OPEN_STORES: usize = 128;

/// Maximum bytes in a project id a store is named by.
const MAX_PROJECT_ID_BYTES: usize = 128;

/// Lets a number of writes through, then fails every one after: as if
/// heiko died there. For the crash model.
#[derive(Debug, Default)]
pub struct Fuse {
    /// Writes left; negative is no limit.
    left: AtomicI64,
}

impl Fuse {
    /// A fuse that lets `writes` through.
    pub fn after(writes: i64) -> Arc<Self> {
        Arc::new(Self {
            left: AtomicI64::new(writes),
        })
    }

    /// A fuse that never blows.
    pub fn never() -> Arc<Self> {
        Self::after(-1)
    }

    fn take(&self) -> Result<(), String> {
        self.left
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| match left {
                0 => None,
                1.. => Some(left - 1),
                _ => Some(left),
            })
            .map(|_| ())
            .map_err(|_| "the store cannot write: heiko closed".into())
    }

    /// Whether it blew.
    pub fn blown(&self) -> bool {
        self.left.load(Ordering::SeqCst) == 0
    }
}

/// Hears that a store changed: what draws from it draws again.
pub type Changed = Arc<dyn Fn() + Send + Sync>;

type StoreScope = (String, String);
type PrefixWatches = BTreeMap<String, watch::Sender<()>>;

#[derive(Default)]
struct WriteWatches(Mutex<BTreeMap<StoreScope, PrefixWatches>>);

impl WriteWatches {
    fn subscribe(
        &self,
        scope: StoreScope,
        prefix: String,
    ) -> watch::Receiver<()> {
        let mut watches = self.0.lock().expect("store write watches");
        watches.retain(|_, prefixes| {
            prefixes.retain(|_, sender| sender.receiver_count() > 0);
            !prefixes.is_empty()
        });
        watches
            .entry(scope)
            .or_default()
            .entry(prefix)
            .or_insert_with(|| watch::channel(()).0)
            .subscribe()
    }

    fn notify<'a>(
        &self,
        scope: &StoreScope,
        keys: impl Clone + Iterator<Item = &'a str>,
    ) {
        let watches = self.0.lock().expect("store write watches");
        if let Some(prefixes) = watches.get(scope) {
            for (prefix, sender) in prefixes {
                if keys.clone().any(|key| key.starts_with(prefix.as_str())) {
                    sender.send_replace(());
                }
            }
        }
    }
}

/// One plugin's store in one project.
pub struct Kv {
    pool: SqlitePool,
    /// Hooks take turns.
    turn: Arc<tokio::sync::Mutex<()>>,
    fuse: Arc<Fuse>,
    changed: Option<Changed>,
    watches: Option<(Arc<WriteWatches>, StoreScope)>,
}

impl std::fmt::Debug for Kv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Kv").finish_non_exhaustive()
    }
}

impl Kv {
    /// The store at `path`, made when missing.
    pub async fn open(path: &Path, fuse: Arc<Fuse>) -> Result<Self, String> {
        Self::open_with_sync(path, fuse, SqliteSynchronous::Normal).await
    }

    async fn open_with_sync(
        path: &Path,
        fuse: Arc<Fuse>,
        synchronous: SqliteSynchronous,
    ) -> Result<Self, String> {
        if let Some(dir) = path.parent() {
            tokio::fs::create_dir_all(dir)
                .await
                .map_err(|error| error.to_string())?;
        }
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(synchronous)
            .busy_timeout(Duration::from_secs(5));
        Self::connect(options, 0, fuse).await
    }

    /// A store in memory, for tests.
    pub async fn memory(fuse: Arc<Fuse>) -> Result<Self, String> {
        let options = SqliteConnectOptions::from_str("sqlite::memory:")
            .map_err(|error| error.to_string())?;
        Self::connect(options, 1, fuse).await
    }

    async fn connect(
        options: SqliteConnectOptions,
        kept: u32,
        fuse: Arc<Fuse>,
    ) -> Result<Self, String> {
        let pool = SqlitePoolOptions::new()
            .min_connections(kept)
            .max_connections(1)
            .idle_timeout(None)
            .max_lifetime(None)
            .acquire_timeout(Duration::from_secs(u64::MAX / 4))
            .connect_with(options)
            .await
            .map_err(|error| error.to_string())?;
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS kv (key TEXT PRIMARY KEY, value TEXT NOT NULL)",
        )
        .execute(&pool)
        .await
        .map_err(|error| error.to_string())?;
        sqlx::query(
            "CREATE VIRTUAL TABLE IF NOT EXISTS kv_fts USING fts5(\
                key UNINDEXED, \
                body, \
                tokenize = 'unicode61'\
            )",
        )
        .execute(&pool)
        .await
        .map_err(|error| error.to_string())?;
        client_receipts::create(&pool).await?;
        let version: i64 = sqlx::query("PRAGMA user_version")
            .fetch_one(&pool)
            .await
            .map_err(|error| error.to_string())?
            .get(0);
        if version < 1 {
            let fail = |error: sqlx::Error| error.to_string();
            let mut tx = pool.begin().await.map_err(fail)?;
            sqlx::query("DELETE FROM kv_fts")
                .execute(&mut *tx)
                .await
                .map_err(fail)?;
            let existing = sqlx::query("SELECT key, value FROM kv")
                .fetch_all(&mut *tx)
                .await
                .map_err(fail)?;
            for row in existing {
                let key: String = row.get(0);
                let raw: String = row.get(1);
                if let Ok(val) = decode(&raw) {
                    let body = searchable_text(&val);
                    if !body.is_empty() {
                        sqlx::query(
                            "INSERT INTO kv_fts (key, body) VALUES (?, ?)",
                        )
                        .bind(&key)
                        .bind(body)
                        .execute(&mut *tx)
                        .await
                        .map_err(fail)?;
                    }
                }
            }
            sqlx::query("PRAGMA user_version = 1")
                .execute(&mut *tx)
                .await
                .map_err(fail)?;
            tx.commit().await.map_err(fail)?;
        }
        Ok(Self {
            pool,
            turn: Arc::default(),
            fuse,
            changed: None,
            watches: None,
        })
    }

    /// The store, telling `changed` after each commit that wrote.
    pub fn with_changed(mut self, changed: Option<Changed>) -> Self {
        self.changed = changed;
        self
    }

    fn did_write<'a>(&self, keys: impl Clone + Iterator<Item = &'a str>) {
        if let Some((watches, scope)) = &self.watches {
            watches.notify(scope, keys);
        }
        if let Some(changed) = &self.changed {
            changed();
        }
    }

    /// A hook's session: its turn, from now until it is dropped.
    pub async fn session(self: &Arc<Self>) -> Session {
        let turn = self.turn.clone().lock_owned().await;
        Session {
            kv: self.clone(),
            _turn: turn,
            written: BTreeMap::new(),
        }
    }

    async fn read(&self, key: &str) -> Result<Option<Value>, String> {
        let row = sqlx::query("SELECT value FROM kv WHERE key = ?")
            .bind(key)
            .fetch_optional(&self.pool)
            .await
            .map_err(|error| error.to_string())?;
        row.map(|row| decode(&row.get::<String, _>(0))).transpose()
    }

    async fn read_many(
        &self,
        keys: &[String],
    ) -> Result<BTreeMap<String, Value>, String> {
        let mut out = BTreeMap::new();
        for chunk in keys.chunks(500) {
            if chunk.is_empty() {
                continue;
            }
            let mut qb = sqlx::QueryBuilder::new(
                "SELECT key, value FROM kv WHERE key IN (",
            );
            let mut sep = qb.separated(", ");
            for key in chunk {
                sep.push_bind(key);
            }
            sep.push_unseparated(")");
            let rows = qb
                .build()
                .fetch_all(&self.pool)
                .await
                .map_err(|error| error.to_string())?;
            for row in rows {
                out.insert(
                    row.get::<String, _>(0),
                    decode(&row.get::<String, _>(1))?,
                );
            }
        }
        Ok(out)
    }

    async fn read_range(
        &self,
        prefix: &str,
        from: Option<&str>,
        to: Option<&str>,
        reverse: bool,
        limit: usize,
    ) -> Result<Vec<(String, Value)>, String> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        // Fast B-tree PRIMARY KEY seek when keys carry no embedded NULs;
        // hex fallback preserves exact byte semantics for NUL-bearing keys.
        let has_nul = prefix.contains('\0')
            || from.is_some_and(|s| s.contains('\0'))
            || to.is_some_and(|s| s.contains('\0'));
        let rows = if !has_nul {
            let lower = match (prefix.is_empty(), from) {
                (true, None) => None,
                (true, Some(f)) => Some(f.to_owned()),
                (false, None) => Some(prefix.to_owned()),
                (false, Some(f)) => Some(f.max(prefix).to_owned()),
            };
            let prefix_upper = next_prefix(prefix);
            let upper = match (prefix_upper.as_deref(), to) {
                (None, None) => None,
                (Some(p), None) => Some(p.to_owned()),
                (None, Some(t)) => Some(t.to_owned()),
                (Some(p), Some(t)) => Some(p.min(t).to_owned()),
            };
            let mut qb = sqlx::QueryBuilder::new("SELECT key, value FROM kv");
            let mut has_where = false;
            if let Some(l) = lower {
                qb.push(" WHERE key >= ").push_bind(l);
                has_where = true;
            }
            if let Some(u) = upper {
                qb.push(if has_where {
                    " AND key < "
                } else {
                    " WHERE key < "
                })
                .push_bind(u);
            }
            qb.push(if reverse {
                " ORDER BY key DESC LIMIT "
            } else {
                " ORDER BY key ASC LIMIT "
            })
            .push_bind(limit as i64);
            qb.build()
                .fetch_all(&self.pool)
                .await
                .map_err(|error| error.to_string())?
        } else {
            let hex_of = |s: &str| -> String {
                s.bytes().map(|byte| format!("{byte:02X}")).collect()
            };
            let p_hex = hex_of(prefix);
            let mut qb = sqlx::QueryBuilder::new(
                "SELECT key, value FROM kv WHERE substr(hex(key), 1, ",
            );
            qb.push_bind(p_hex.len() as i64)
                .push(") = ")
                .push_bind(p_hex);
            if let Some(f) = from.map(hex_of) {
                qb.push(" AND hex(key) >= ").push_bind(f);
            }
            if let Some(t) = to.map(hex_of) {
                qb.push(" AND hex(key) < ").push_bind(t);
            }
            qb.push(if reverse {
                " ORDER BY hex(key) DESC LIMIT "
            } else {
                " ORDER BY hex(key) ASC LIMIT "
            })
            .push_bind(limit as i64);
            qb.build()
                .fetch_all(&self.pool)
                .await
                .map_err(|error| error.to_string())?
        };
        rows.iter()
            .map(|row| {
                Ok((row.get::<String, _>(0), decode(&row.get::<String, _>(1))?))
            })
            .collect()
    }

    async fn read_prefix(
        &self,
        prefix: &str,
    ) -> Result<BTreeMap<String, Value>, String> {
        Ok(self
            .read_range(prefix, None, None, false, MAX_LIST_ROWS)
            .await?
            .into_iter()
            .collect())
    }

    /// Every key and value, for tests and export.
    pub async fn everything(&self) -> Result<BTreeMap<String, Value>, String> {
        self.read_prefix("").await
    }
}

/// Exclusive upper bound string for UTF-8 prefix queries (`"log:"` -> `"log;"`),
/// or `None` when `prefix` is empty or consists solely of `\u{10FFFF}`.
fn next_prefix(prefix: &str) -> Option<String> {
    if prefix.is_empty() {
        return None;
    }
    let mut chars: Vec<char> = prefix.chars().collect();
    while let Some(last) = chars.pop() {
        let next = match u32::from(last) {
            0xD7FF => Some('\u{E000}'),
            0x10FFFF => None,
            code => char::from_u32(code + 1),
        };
        if let Some(next) = next {
            chars.push(next);
            return Some(chars.into_iter().collect());
        }
    }
    None
}

/// Extracts searchable plain text from a stored JSON value. If `value` is an
/// object with a string `"search"` field, returns that field verbatim;
/// otherwise joins every string and number leaf in `value` separated by `\n`.
pub fn searchable_text(value: &Value) -> String {
    if let Value::Object(map) = value
        && let Some(Value::String(explicit)) = map.get("search")
    {
        return explicit.clone();
    }
    fn collect(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(s) if !s.is_empty() => out.push(s.clone()),
            Value::Number(n) => out.push(n.to_string()),
            Value::Array(items) => {
                for item in items {
                    collect(item, out);
                }
            }
            Value::Object(map) => {
                for val in map.values() {
                    collect(val, out);
                }
            }
            _ => {}
        }
    }
    let mut parts = Vec::new();
    collect(value, &mut parts);
    parts.join("\n")
}

/// Lowercased alphanumeric tokens matching SQLite's `unicode61` tokenizer.
fn search_tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                current.push(lower);
            }
        } else if !current.is_empty() {
            out.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn decode(text: &str) -> Result<Value, String> {
    serde_json::from_str(text)
        .map_err(|error| format!("a stored value: {error}"))
}

/// What one hook reads and writes of a store, in its turn.
#[derive(Debug)]
pub struct Session {
    kv: Arc<Kv>,
    _turn: tokio::sync::OwnedMutexGuard<()>,
    /// What it wrote: a value, or `None` for a key it deleted.
    written: BTreeMap<String, Option<Value>>,
}

impl Session {
    pub async fn get(&self, key: &str) -> Result<Option<Value>, String> {
        match self.written.get(key) {
            Some(written) => Ok(written.clone()),
            None => self.kv.read(key).await,
        }
    }

    /// Batch lookup of up to [`MAX_GET_MANY_KEYS`] keys in one SQLite round-trip,
    /// overlaying uncommitted writes in this session.
    pub async fn get_many(
        &self,
        keys: &[String],
    ) -> Result<BTreeMap<String, Value>, String> {
        if keys.len() > MAX_GET_MANY_KEYS {
            return Err(format!(
                "store_get_many requested {} keys; at most {MAX_GET_MANY_KEYS}",
                keys.len()
            ));
        }
        let mut out = BTreeMap::new();
        let mut missing = Vec::new();
        for key in keys {
            match self.written.get(key) {
                Some(Some(val)) => {
                    out.insert(key.clone(), val.clone());
                }
                Some(None) => {}
                None => missing.push(key.clone()),
            }
        }
        missing.sort();
        missing.dedup();
        if !missing.is_empty() {
            for (k, v) in self.kv.read_many(&missing).await? {
                out.insert(k, v);
            }
        }
        Ok(out)
    }

    pub fn put(&mut self, key: &str, value: Value) {
        self.written.insert(key.to_owned(), Some(value));
    }

    /// Like [`Self::put`], enforcing [`MAX_KEY_BYTES`] and [`MAX_VALUE_BYTES`].
    pub fn try_put(&mut self, key: &str, value: Value) -> Result<(), String> {
        validate_put(key, &value)?;
        self.written.insert(key.to_owned(), Some(value));
        Ok(())
    }

    pub fn delete(&mut self, key: &str) {
        self.written.insert(key.to_owned(), None);
    }

    /// Every key starting with `prefix`, with its value, in key order.
    pub async fn list(
        &self,
        prefix: &str,
    ) -> Result<Vec<(String, Value)>, String> {
        self.list_range(prefix, ListOpts::default()).await
    }

    /// Keys starting with `prefix` within optional `[from, to)` bounds, ordered
    /// ascending or descending, capped at [`MAX_LIST_ROWS`].
    pub async fn list_range(
        &self,
        prefix: &str,
        opts: ListOpts<'_>,
    ) -> Result<Vec<(String, Value)>, String> {
        let cap = opts.limit.unwrap_or(MAX_LIST_ROWS).min(MAX_LIST_ROWS);
        if cap == 0 {
            return Ok(Vec::new());
        }
        let db_limit = cap.saturating_add(self.written.len());
        let rows = self
            .kv
            .read_range(prefix, opts.from, opts.to, opts.reverse, db_limit)
            .await?;
        let mut found: BTreeMap<String, Value> = rows.into_iter().collect();
        for (key, value) in &self.written {
            if !key.starts_with(prefix) {
                continue;
            }
            if opts.from.is_some_and(|f| key.as_str() < f) {
                continue;
            }
            if opts.to.is_some_and(|t| key.as_str() >= t) {
                continue;
            }
            match value {
                Some(v) => {
                    found.insert(key.clone(), v.clone());
                }
                None => {
                    found.remove(key);
                }
            }
        }
        let iter: Box<dyn Iterator<Item = (String, Value)>> = if opts.reverse {
            Box::new(found.into_iter().rev())
        } else {
            Box::new(found.into_iter())
        };
        Ok(iter.take(cap).collect())
    }

    /// Full-text search over values whose keys start with `prefix`:
    /// - `regex_mode = true`: case-insensitive multiline regex scan, newest key
    ///   first, streaming from SQLite without loading the entire table.
    /// - `regex_mode = false`: SQLite FTS5 BM25 ranked search (falling back to
    ///   literal case-insensitive substring match when `query` has no
    ///   alphanumeric tokens), overlaying uncommitted writes in this session.
    pub async fn search(
        &self,
        prefix: &str,
        query: &str,
        regex_mode: bool,
        limit: usize,
    ) -> Result<Vec<(String, Value, Option<f64>)>, String> {
        let cap = limit.min(MAX_SEARCH_LIMIT);
        if cap == 0 || query.trim().is_empty() {
            if regex_mode {
                let _ = heiko_luau::pure::regex_is_match(
                    &format!("(?im)(?:{query})"),
                    "",
                )?;
            }
            return Ok(Vec::new());
        }
        if regex_mode {
            return self
                .search_regex_pattern(prefix, &format!("(?im)(?:{query})"), cap)
                .await;
        }
        let mut tokens = search_tokens(query);
        tokens.sort();
        tokens.dedup();
        if tokens.is_empty() {
            let escaped = escape_regex_literal(query.trim());
            return self
                .search_regex_pattern(
                    prefix,
                    &format!("(?im)(?:{escaped})"),
                    cap,
                )
                .await;
        }
        let fts_expr = tokens
            .iter()
            .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
            .collect::<Vec<_>>()
            .join(" OR ");
        let fetch_limit = cap.saturating_add(self.written.len());
        let has_nul = prefix.contains('\0');
        let rows = if !has_nul {
            let lower = (!prefix.is_empty()).then(|| prefix.to_owned());
            let upper = next_prefix(prefix);
            let mut qb = sqlx::QueryBuilder::new(
                "SELECT kv.key, kv.value, -bm25(kv_fts) AS score \
                 FROM kv_fts JOIN kv ON kv.key = kv_fts.key \
                 WHERE kv_fts MATCH ",
            );
            qb.push_bind(&fts_expr);
            if let Some(l) = lower {
                qb.push(" AND kv.key >= ").push_bind(l);
            }
            if let Some(u) = upper {
                qb.push(" AND kv.key < ").push_bind(u);
            }
            qb.push(" ORDER BY score DESC, kv.key DESC LIMIT ")
                .push_bind(fetch_limit as i64);
            qb.build()
                .fetch_all(&self.kv.pool)
                .await
                .map_err(|error| error.to_string())?
        } else {
            let p_hex: String =
                prefix.bytes().map(|b| format!("{b:02X}")).collect();
            sqlx::query(
                "SELECT kv.key, kv.value, -bm25(kv_fts) AS score \
                 FROM kv_fts JOIN kv ON kv.key = kv_fts.key \
                 WHERE kv_fts MATCH ? AND substr(hex(kv.key), 1, ?) = ? \
                 ORDER BY score DESC, kv.key DESC LIMIT ?",
            )
            .bind(&fts_expr)
            .bind(p_hex.len() as i64)
            .bind(p_hex)
            .bind(fetch_limit as i64)
            .fetch_all(&self.kv.pool)
            .await
            .map_err(|error| error.to_string())?
        };
        let mut hits: Vec<(String, Value, f64)> = Vec::new();
        for row in rows {
            let key: String = row.get(0);
            if self.written.contains_key(&key) {
                continue;
            }
            let val = decode(&row.get::<String, _>(1))?;
            let score: f64 = row.get(2);
            hits.push((key, val, score.max(0.0)));
        }
        // Overlay uncommitted writes in `self.written` so read-your-writes holds.
        for (key, maybe_val) in &self.written {
            if !key.starts_with(prefix) {
                continue;
            }
            if let Some(val) = maybe_val {
                let doc_tokens = search_tokens(&searchable_text(val));
                if doc_tokens.is_empty() {
                    continue;
                }
                let mut matched = 0usize;
                for qt in &tokens {
                    if doc_tokens.iter().any(|dt| dt == qt) {
                        matched += 1;
                    }
                }
                if matched > 0 {
                    let score = (matched as f64)
                        / (1.0 + (doc_tokens.len() as f64) * 0.02);
                    hits.push((key.clone(), val.clone(), score));
                }
            }
        }
        hits.sort_by(|a, b| b.2.total_cmp(&a.2).then_with(|| b.0.cmp(&a.0)));
        hits.truncate(cap);
        Ok(hits.into_iter().map(|(k, v, s)| (k, v, Some(s))).collect())
    }

    async fn search_regex_pattern(
        &self,
        prefix: &str,
        pattern: &str,
        cap: usize,
    ) -> Result<Vec<(String, Value, Option<f64>)>, String> {
        use futures_util::TryStreamExt as _;
        // Validate regex upfront even when the table is empty.
        let _ = heiko_luau::pure::regex_is_match(pattern, "")?;

        // Dirty entries in descending key order to merge with the SQLite DESC cursor.
        let dirty: Vec<(&str, Option<&Value>)> = self
            .written
            .iter()
            .rev()
            .filter(|(k, _)| k.starts_with(prefix))
            .map(|(k, v)| (k.as_str(), v.as_ref()))
            .collect();
        let mut dirty_idx = 0usize;

        let has_nul = prefix.contains('\0');
        let mut qb = if has_nul {
            let p_hex: String =
                prefix.bytes().map(|b| format!("{b:02X}")).collect();
            let mut qb = sqlx::QueryBuilder::new(
                "SELECT key, value FROM kv WHERE substr(hex(key), 1, ",
            );
            qb.push_bind(p_hex.len() as i64)
                .push(") = ")
                .push_bind(p_hex)
                .push(" ORDER BY hex(key) DESC");
            qb
        } else {
            let lower = (!prefix.is_empty()).then(|| prefix.to_owned());
            let upper = next_prefix(prefix);
            let mut qb = sqlx::QueryBuilder::new("SELECT key, value FROM kv");
            let mut has_where = false;
            if let Some(l) = lower {
                qb.push(" WHERE key >= ").push_bind(l);
                has_where = true;
            }
            if let Some(u) = upper {
                qb.push(if has_where {
                    " AND key < "
                } else {
                    " WHERE key < "
                })
                .push_bind(u);
            }
            qb.push(" ORDER BY key DESC");
            qb
        };

        let mut out = Vec::new();
        let query = qb.build();
        let mut stream = query.fetch(&self.kv.pool);
        while let Some(row) =
            stream.try_next().await.map_err(|error| error.to_string())?
        {
            let db_key: String = row.get(0);
            while dirty_idx < dirty.len()
                && dirty[dirty_idx].0 > db_key.as_str()
            {
                let (dk, dv) = dirty[dirty_idx];
                dirty_idx += 1;
                if let Some(val) = dv
                    && heiko_luau::pure::regex_is_match(
                        pattern,
                        &searchable_text(val),
                    )?
                {
                    out.push((dk.to_owned(), val.clone(), None));
                    if out.len() >= cap {
                        return Ok(out);
                    }
                }
            }
            if dirty_idx < dirty.len() && dirty[dirty_idx].0 == db_key.as_str()
            {
                let (dk, dv) = dirty[dirty_idx];
                dirty_idx += 1;
                if let Some(val) = dv
                    && heiko_luau::pure::regex_is_match(
                        pattern,
                        &searchable_text(val),
                    )?
                {
                    out.push((dk.to_owned(), val.clone(), None));
                    if out.len() >= cap {
                        return Ok(out);
                    }
                }
                continue;
            }
            let val = decode(&row.get::<String, _>(1))?;
            if heiko_luau::pure::regex_is_match(
                pattern,
                &searchable_text(&val),
            )? {
                out.push((db_key, val, None));
                if out.len() >= cap {
                    return Ok(out);
                }
            }
        }
        while dirty_idx < dirty.len() {
            let (dk, dv) = dirty[dirty_idx];
            dirty_idx += 1;
            if let Some(val) = dv
                && heiko_luau::pure::regex_is_match(
                    pattern,
                    &searchable_text(val),
                )?
            {
                out.push((dk.to_owned(), val.clone(), None));
                if out.len() >= cap {
                    return Ok(out);
                }
            }
        }
        Ok(out)
    }

    /// Writes what the hook wrote so far, in one transaction, keeping the
    /// session open.
    pub async fn flush(&mut self) -> Result<(), String> {
        if self.written.is_empty() {
            return Ok(());
        }
        let fail = |error: sqlx::Error| error.to_string();
        let mut tx = self.kv.pool.begin().await.map_err(fail)?;
        for (key, value) in &self.written {
            self.kv.fuse.take()?;
            write(&mut tx, key, value.as_ref()).await.map_err(fail)?;
        }
        self.kv.fuse.take()?;
        tx.commit().await.map_err(fail)?;
        let written = std::mem::take(&mut self.written);
        self.kv.did_write(written.keys().map(String::as_str));
        Ok(())
    }

    /// Writes what the hook wrote, in one transaction.
    pub async fn commit(mut self) -> Result<(), String> {
        self.flush().await
    }
}

fn validate_put(key: &str, value: &Value) -> Result<(), String> {
    if key.len() > MAX_KEY_BYTES {
        return Err(format!(
            "store key is {} bytes; at most {MAX_KEY_BYTES} bytes",
            key.len()
        ));
    }
    let encoded = value.to_string();
    if encoded.len() > MAX_VALUE_BYTES {
        return Err(format!(
            "store value is {} bytes; at most {MAX_VALUE_BYTES} bytes",
            encoded.len()
        ));
    }
    Ok(())
}

async fn write(
    tx: &mut sqlx::SqliteConnection,
    key: &str,
    value: Option<&Value>,
) -> Result<(), sqlx::Error> {
    match value {
        Some(value) => {
            sqlx::query(
                "INSERT INTO kv (key, value) VALUES (?, ?) \
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            )
            .bind(key)
            .bind(value.to_string())
            .execute(&mut *tx)
            .await?;
            sqlx::query("DELETE FROM kv_fts WHERE key = ?")
                .bind(key)
                .execute(&mut *tx)
                .await?;
            let body = searchable_text(value);
            if !body.is_empty() {
                sqlx::query("INSERT INTO kv_fts (key, body) VALUES (?, ?)")
                    .bind(key)
                    .bind(body)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        None => {
            sqlx::query("DELETE FROM kv WHERE key = ?")
                .bind(key)
                .execute(&mut *tx)
                .await?;
            sqlx::query("DELETE FROM kv_fts WHERE key = ?")
                .bind(key)
                .execute(&mut *tx)
                .await?;
        }
    }
    Ok(())
}

/// The name of a plugin's store of the whole app, not of a project:
/// what its `app`, its jobs and its page of the app keep (ADR 0050, gap
/// H). No project's id starts with a dot.
pub const APP: &str = ".app";

type StoreCell = Arc<tokio::sync::OnceCell<Arc<Kv>>>;

/// Every Luau plugin's stores, opened as they are first asked for: in
/// `dir`, `<plugin>/<project id>.db`, or in memory.
#[derive(Default)]
pub struct Stores {
    dir: Option<PathBuf>,
    open: RwLock<HashMap<(String, String), StoreCell>>,
    client_operations: tokio::sync::OnceCell<Arc<Kv>>,
    client_effects: tokio::sync::OnceCell<Arc<client_effects::Ledger>>,
    /// By plugin, the projects its folder held when first looked at:
    /// what it gets since is opened here, so a job that asks each second
    /// reads the folder once.
    on_disk: RwLock<HashMap<String, Vec<String>>>,
    fuse: Option<Arc<Fuse>>,
    changed: Option<Changed>,
    watches: Arc<WriteWatches>,
}

impl std::fmt::Debug for Stores {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stores")
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
}

impl Stores {
    pub fn at(dir: PathBuf) -> Self {
        Self {
            dir: Some(dir),
            ..Self::default()
        }
    }

    /// Stores in memory, for tests.
    pub fn memory() -> Self {
        Self::default()
    }

    /// Stores that tell `changed` after each commit that wrote.
    pub fn with_changed(mut self, changed: Changed) -> Self {
        self.changed = Some(changed);
        self
    }

    /// Stores opened from now on write through `fuse`: for the crash
    /// model.
    pub fn with_fuse(mut self, fuse: Arc<Fuse>) -> Self {
        self.fuse = Some(fuse);
        self
    }

    pub(crate) fn watch_prefix(
        &self,
        provider: &str,
        project: &str,
        prefix: String,
    ) -> watch::Receiver<()> {
        self.watches
            .subscribe((provider.to_owned(), project.to_owned()), prefix)
    }

    pub(crate) async fn client_operations(&self) -> Result<Arc<Kv>, String> {
        self.client_operations
            .get_or_try_init(|| async {
                let fuse = self.fuse.clone().unwrap_or_else(Fuse::never);
                let kv = match &self.dir {
                    Some(dir) => {
                        Kv::open(&dir.join(".client-operations.db"), fuse)
                            .await?
                    }
                    None => Kv::memory(fuse).await?,
                };
                Ok(Arc::new(kv))
            })
            .await
            .cloned()
    }

    pub(crate) async fn client_effects(
        &self,
    ) -> Result<Arc<client_effects::Ledger>, client_receipts::Error> {
        self.client_effects
            .get_or_try_init(|| async {
                use heiko_ai::files::AccountLock;

                let storage = client_receipts::Error::Storage;
                let fuse = self.fuse.clone().unwrap_or_else(Fuse::never);
                let (kv, lock) = match &self.dir {
                    Some(dir) => {
                        let effects = dir.join(".client-effects");
                        let lock = tokio::time::timeout(
                            Duration::from_secs(2),
                            AccountLock::acquire(&effects.join("owner.lock")),
                        )
                        .await
                        .map_err(|_| client_receipts::Error::Busy)?
                        .map_err(|error| storage(error.to_string()))?;
                        let kv = Kv::open_with_sync(
                            &effects.join("receipts.db"),
                            fuse,
                            SqliteSynchronous::Full,
                        )
                        .await
                        .map_err(storage)?;
                        (kv, Some(lock))
                    }
                    None => (Kv::memory(fuse).await.map_err(storage)?, None),
                };
                Ok(Arc::new(
                    client_effects::Ledger::open(Arc::new(kv), lock).await?,
                ))
            })
            .await
            .cloned()
    }

    pub(crate) async fn existing_client_project(
        &self,
        plugin: &str,
        project: &str,
    ) -> Result<Option<Arc<Kv>>, String> {
        let key = (plugin.to_owned(), project.to_owned());
        if let Some(store) = self
            .open
            .read()
            .expect("not poisoned")
            .get(&key)
            .and_then(|cell| cell.get())
            .cloned()
        {
            return Ok(Some(store));
        }
        let Some(dir) = &self.dir else {
            return Ok(None);
        };
        let path = dir.join(plugin).join(format!("{}.db", safe(project)));
        if tokio::fs::try_exists(path)
            .await
            .map_err(|error| error.to_string())?
        {
            self.of(plugin, project).await.map(Some)
        } else {
            Ok(None)
        }
    }

    /// `plugin`'s store in the project with the id `project`: its own
    /// database, which holds no other project's keys.
    pub async fn of(
        &self,
        plugin: &str,
        project: &str,
    ) -> Result<Arc<Kv>, String> {
        if project.is_empty()
            || project.len() > MAX_PROJECT_ID_BYTES
            || project.bytes().any(|b| b == 0)
        {
            return Err(format!(
                "`{project}` is not a valid project id for a store"
            ));
        }
        let key = (plugin.to_owned(), project.to_owned());
        let existing = {
            let open = self.open.read().expect("not poisoned");
            open.get(&key).cloned()
        };
        let cell = match existing {
            Some(cell) => {
                if let Some(kv) = cell.get() {
                    return Ok(kv.clone());
                }
                cell
            }
            None => {
                let mut open = self.open.write().expect("not poisoned");
                if let Some(cell) = open.get(&key) {
                    cell.clone()
                } else {
                    if open.len() >= MAX_OPEN_STORES {
                        if let Some(evict) = open
                            .iter()
                            .find(|(_, cell)| {
                                Arc::strong_count(cell) == 1
                                    && cell.get().is_some_and(|kv| {
                                        Arc::strong_count(kv) == 1
                                    })
                            })
                            .map(|(k, _)| k.clone())
                        {
                            open.remove(&evict);
                        } else {
                            return Err(format!(
                                "too many plugin stores are open at once (limit {MAX_OPEN_STORES})"
                            ));
                        }
                    }
                    let cell = Arc::new(tokio::sync::OnceCell::new());
                    open.insert(key.clone(), cell.clone());
                    cell
                }
            }
        };
        let result = cell
            .get_or_try_init(|| async {
                let fuse = self.fuse.clone().unwrap_or_else(Fuse::never);
                let kv = match &self.dir {
                    Some(dir) => {
                        let file = dir
                            .join(plugin)
                            .join(format!("{}.db", safe(project)));
                        Kv::open(&file, fuse).await?
                    }
                    None => Kv::memory(fuse).await?,
                };
                let mut kv = kv.with_changed(self.changed.clone());
                kv.watches = Some((self.watches.clone(), key.clone()));
                Ok::<Arc<Kv>, String>(Arc::new(kv))
            })
            .await
            .cloned();
        if result.is_err() {
            let mut open = self.open.write().expect("not poisoned");
            if open
                .get(&key)
                .is_some_and(|current| Arc::ptr_eq(current, &cell))
            {
                open.remove(&key);
            }
        }
        result
    }

    /// The ids of the projects `plugin` keeps a store in: on disk, and
    /// opened; its store of the app ([`APP`]) is no project's.
    /// The folder is read the first time; stores made since are opened.
    pub async fn projects_of(&self, plugin: &str) -> Vec<String> {
        let mut projects: Vec<String> = self
            .open
            .read()
            .expect("not poisoned")
            .keys()
            .filter(|(of, _)| of == plugin)
            .map(|(_, project)| project.clone())
            .collect();
        let disk_projects = {
            let on_disk = self.on_disk.read().expect("not poisoned");
            on_disk.get(plugin).cloned()
        };
        let disk_projects = match disk_projects {
            Some(found) => found,
            None => {
                let mut found = Vec::new();
                if let Some(dir) = &self.dir
                    && let Ok(mut files) =
                        tokio::fs::read_dir(dir.join(plugin)).await
                {
                    while let Ok(Some(file)) = files.next_entry().await {
                        let name =
                            file.file_name().to_string_lossy().into_owned();
                        if let Some(project) =
                            name.strip_suffix(".db").and_then(unsafe_name)
                        {
                            found.push(project);
                        }
                    }
                }
                self.on_disk
                    .write()
                    .expect("not poisoned")
                    .entry(plugin.to_owned())
                    .or_insert(found)
                    .clone()
            }
        };
        for project in disk_projects {
            if !projects.contains(&project) {
                projects.push(project);
            }
        }
        projects.retain(|project| project != APP);
        projects.sort();
        projects
    }

    /// Forgets the stores opened, as a new process would.
    pub async fn close(&self) {
        self.open.write().expect("not poisoned").clear();
        self.on_disk.write().expect("not poisoned").clear();
    }
}

/// The project id a file's name `safe` stands for: [`safe`] read back.
fn unsafe_name(safe: &str) -> Option<String> {
    let mut bytes = Vec::new();
    let mut rest = safe.bytes();
    while let Some(byte) = rest.next() {
        if byte == b'%' {
            let hex = [rest.next()?, rest.next()?];
            bytes.push(
                u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?,
            );
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).ok()
}

fn escape_regex_literal(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    for ch in text.chars() {
        if matches!(
            ch,
            '\\' | '.'
                | '+'
                | '*'
                | '?'
                | '('
                | ')'
                | '|'
                | '['
                | ']'
                | '{'
                | '}'
                | '^'
                | '$'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// The project id `project` as a file's name: what is not a letter, a
/// digit, `-`, `_` or `.` written as `%xx`.
fn safe(project: &str) -> String {
    project
        .bytes()
        .map(|byte| match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => {
                (byte as char).to_string()
            }
            other => format!("%{other:02x}"),
        })
        .collect()
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use hegel::generators as gs;
    use serde_json::json;

    use super::*;

    #[tokio::test]
    async fn store_enforces_key_value_project_id_and_pool_limits() {
        let stores = Stores::memory();
        assert!(stores.of("p", "").await.is_err());
        assert!(stores.of("p", "bad\0name").await.is_err());
        assert!(
            stores
                .of("p", &"a".repeat(MAX_PROJECT_ID_BYTES + 1))
                .await
                .is_err()
        );

        let kv = stores.of("p", "ok").await.unwrap();
        let mut session = kv.session().await;
        assert!(
            session
                .try_put(&"k".repeat(MAX_KEY_BYTES + 1), json!(1))
                .is_err()
        );
        assert!(
            session
                .try_put("k", json!("x".repeat(MAX_VALUE_BYTES + 1)))
                .is_err()
        );
        session.try_put("ok", json!("value")).unwrap();
        session.commit().await.unwrap();

        // Opening more than MAX_OPEN_STORES idle stores evicts idle pools
        // so the map stays bounded at MAX_OPEN_STORES.
        drop(kv);
        for i in 0..(MAX_OPEN_STORES + 16) {
            let _ = stores.of("p", &format!("r-{i}")).await.unwrap();
        }
        assert!(
            stores.open.read().expect("not poisoned").len() <= MAX_OPEN_STORES
        );
    }

    #[hegel::test(test_cases = 100)]
    fn store_try_put_boundary_matches_limits(tc: hegel::TestCase) {
        let key_len = tc.draw(hegel::one_of!(
            gs::sampled_from(
                vec![0usize, 1, MAX_KEY_BYTES, MAX_KEY_BYTES + 1,]
            ),
            gs::integers::<usize>().max_value(MAX_KEY_BYTES + 32),
        ));
        let str_len = tc.draw(hegel::one_of!(
            gs::sampled_from(vec![
                0usize,
                16,
                MAX_VALUE_BYTES - 2,
                MAX_VALUE_BYTES - 1,
            ]),
            gs::integers::<usize>().max_value(64),
        ));
        let key = "k".repeat(key_len);
        let value = json!("v".repeat(str_len));
        let encoded_len = value.to_string().len();

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async move {
            let kv = Arc::new(Kv::memory(Fuse::never()).await.unwrap());
            let mut session = kv.session().await;
            let res = session.try_put(&key, value);
            let should_ok =
                key_len <= MAX_KEY_BYTES && encoded_len <= MAX_VALUE_BYTES;
            assert_eq!(res.is_ok(), should_ok);
        });
    }

    #[tokio::test]
    async fn get_many_list_range_and_fts_regex_search_respect_dirty_overlays() {
        let kv = Arc::new(Kv::memory(Fuse::never()).await.unwrap());
        {
            let mut s = kv.session().await;
            s.put(
                "log:0000",
                json!({
                    "id": 0,
                    "search": "#0 2026-12-01 nix build requires path:$PWD in jj workspaces",
                    "text": "nix build requires path:$PWD in jj workspaces"
                }),
            );
            s.put(
                "log:0001",
                json!({
                    "id": 1,
                    "search": "#1 2026-12-02 réunion João São Paulo coração",
                    "text": "réunion João São Paulo coração"
                }),
            );
            s.put(
                "log:0002",
                json!({
                    "id": 2,
                    "search": "#2 2026-12-03 cargo nextest run --release",
                    "text": "cargo nextest run --release"
                }),
            );
            s.put(
                "other:0000",
                json!({ "text": "nix build unrelated prefix" }),
            );
            s.commit().await.unwrap();
        }

        let mut s = kv.session().await;
        // Uncommitted dirty mutations before reads/searches.
        s.delete("log:0000");
        s.put(
            "log:0003",
            json!({
                "id": 3,
                "search": "#3 2026-12-04 uncommitted nix build flake check",
                "text": "uncommitted nix build flake check"
            }),
        );

        let batch = s
            .get_many(&[
                "log:0000".into(),
                "log:0001".into(),
                "log:0003".into(),
                "log:9999".into(),
            ])
            .await
            .unwrap();
        assert_eq!(batch.len(), 2);
        assert!(batch.contains_key("log:0001"));
        assert!(batch.contains_key("log:0003"));

        let rev = s
            .list_range(
                "log:",
                ListOpts {
                    from: Some("log:0001"),
                    to: Some("log:0004"),
                    limit: Some(2),
                    reverse: true,
                },
            )
            .await
            .unwrap();
        let rev_keys: Vec<&str> = rev.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(rev_keys, vec!["log:0003", "log:0002"]);

        // BM25 finds the uncommitted log:0003, skips deleted log:0000 and other:0000,
        // and tolerates arbitrary punctuation (`--release`, `path:$PWD`).
        let bm25_hits = s
            .search("log:", "nix build --path:$PWD", false, 10)
            .await
            .unwrap();
        let bm25_keys: Vec<&str> =
            bm25_hits.iter().map(|(k, _, _)| k.as_str()).collect();
        assert_eq!(bm25_keys, vec!["log:0003"]);

        // Unicode BM25 & regex search.
        let unicode_bm25 =
            s.search("log:", "coração", false, 10).await.unwrap();
        assert_eq!(unicode_bm25.len(), 1);
        assert_eq!(unicode_bm25[0].0, "log:0001");

        let rx_hits = s
            .search("log:", "^#[12] 2026-12-0[23]", true, 10)
            .await
            .unwrap();
        let rx_keys: Vec<&str> =
            rx_hits.iter().map(|(k, _, _)| k.as_str()).collect();
        assert_eq!(rx_keys, vec!["log:0002", "log:0001"]);

        // Invalid regex surfaces cleanly as an error.
        assert!(s.search("log:", "[unclosed", true, 10).await.is_err());

        // Surrogate gap `\u{D7FF}` prefix does not leak `\u{E000}` sibling keys.
        s.put("a\u{D7FF}1", json!("inside"));
        s.put("a\u{E000}1", json!("outside"));
        let gap = s.list("a\u{D7FF}").await.unwrap();
        assert_eq!(gap.len(), 1);
        assert_eq!(gap[0].0, "a\u{D7FF}1");
    }

    #[hegel::test(test_cases = 100)]
    fn list_range_and_get_many_match_btreemap_oracle(tc: hegel::TestCase) {
        let entries = tc.draw(
            gs::vecs(gs::tuples!(
                gs::text().max_size(12),
                gs::integers::<i64>().min_value(-100).max_value(100),
            ))
            .max_size(25),
        );
        let dirty = tc.draw(
            gs::vecs(gs::tuples!(
                gs::text().max_size(12),
                gs::optional(
                    gs::integers::<i64>().min_value(-100).max_value(100)
                ),
            ))
            .max_size(15),
        );
        let prefix = tc.draw(gs::text().max_size(4));
        let reverse = tc.draw(gs::booleans());
        let limit = tc.draw(gs::integers::<usize>().min_value(0).max_value(30));

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async move {
            let kv = Arc::new(Kv::memory(Fuse::never()).await.unwrap());
            let mut oracle: BTreeMap<String, Value> = BTreeMap::new();
            {
                let mut s = kv.session().await;
                for (k, v) in entries {
                    let val = json!(v);
                    oracle.insert(k.clone(), val.clone());
                    s.put(&k, val);
                }
                s.commit().await.unwrap();
            }
            let mut s = kv.session().await;
            let mut probe_keys = Vec::new();
            for (k, maybe_v) in dirty {
                probe_keys.push(k.clone());
                match maybe_v {
                    Some(v) => {
                        let val = json!(v);
                        oracle.insert(k.clone(), val.clone());
                        s.put(&k, val);
                    }
                    None => {
                        oracle.remove(&k);
                        s.delete(&k);
                    }
                }
            }
            for k in oracle.keys().take(10) {
                probe_keys.push(k.clone());
            }

            let got_many = s.get_many(&probe_keys).await.unwrap();
            for k in &probe_keys {
                assert_eq!(got_many.get(k), oracle.get(k));
            }

            let actual = s
                .list_range(
                    &prefix,
                    ListOpts {
                        from: None,
                        to: None,
                        limit: Some(limit),
                        reverse,
                    },
                )
                .await
                .unwrap();
            let mut expected: Vec<(String, Value)> = oracle
                .into_iter()
                .filter(|(k, _)| k.starts_with(&prefix))
                .collect();
            if reverse {
                expected.reverse();
            }
            expected.truncate(limit);
            assert_eq!(actual, expected);
        });
    }
}

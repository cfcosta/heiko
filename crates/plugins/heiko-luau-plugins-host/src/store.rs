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

/// Maximum bytes in a single KV key.
pub const MAX_KEY_BYTES: usize = 4 * 1024;

/// Maximum serialized JSON bytes in a single KV value.
pub const MAX_VALUE_BYTES: usize = 1024 * 1024;

/// Maximum rows returned by a single `store_list` prefix scan.
pub const MAX_LIST_ROWS: usize = 10_000;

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
        let left = self.left.load(Ordering::SeqCst);
        if left < 0 {
            return Ok(());
        }
        if left == 0 {
            return Err("the store cannot write: heiko closed".into());
        }
        self.left.fetch_sub(1, Ordering::SeqCst);
        Ok(())
    }

    /// Whether it blew.
    pub fn blown(&self) -> bool {
        self.left.load(Ordering::SeqCst) == 0
    }
}

/// Hears that a store changed: what draws from it draws again.
pub type Changed = Arc<dyn Fn() + Send + Sync>;

/// One plugin's store in one project.
pub struct Kv {
    pool: SqlitePool,
    /// Hooks take turns.
    turn: Arc<tokio::sync::Mutex<()>>,
    fuse: Arc<Fuse>,
    changed: Option<Changed>,
}

impl std::fmt::Debug for Kv {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Kv").finish_non_exhaustive()
    }
}

impl Kv {
    /// The store at `path`, made when missing.
    pub async fn open(path: &Path, fuse: Arc<Fuse>) -> Result<Self, String> {
        if let Some(dir) = path.parent() {
            tokio::fs::create_dir_all(dir)
                .await
                .map_err(|error| error.to_string())?;
        }
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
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
        Ok(Self {
            pool,
            turn: Arc::default(),
            fuse,
            changed: None,
        })
    }

    /// The store, telling `changed` after each commit that wrote.
    pub fn with_changed(mut self, changed: Option<Changed>) -> Self {
        self.changed = changed;
        self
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

    async fn read_prefix(
        &self,
        prefix: &str,
    ) -> Result<BTreeMap<String, Value>, String> {
        // By the hex of its bytes: SQLite's substr reads text only up to
        // its first NUL, so a key with one matched no prefix as text.
        let hex: String =
            prefix.bytes().map(|byte| format!("{byte:02X}")).collect();
        let rows = sqlx::query(
            "SELECT key, value FROM kv WHERE substr(hex(key), 1, ?) = ? \
             ORDER BY key LIMIT ?",
        )
        .bind(hex.len() as i64)
        .bind(hex)
        .bind(MAX_LIST_ROWS as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(|error| error.to_string())?;
        rows.iter()
            .map(|row| {
                Ok((row.get::<String, _>(0), decode(&row.get::<String, _>(1))?))
            })
            .collect()
    }

    /// Every key and value, for tests and export.
    pub async fn everything(&self) -> Result<BTreeMap<String, Value>, String> {
        self.read_prefix("").await
    }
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

    pub fn put(&mut self, key: &str, value: Value) {
        self.written.insert(key.to_owned(), Some(value));
    }

    /// Like [`Self::put`], enforcing [`MAX_KEY_BYTES`] and [`MAX_VALUE_BYTES`].
    pub fn try_put(&mut self, key: &str, value: Value) -> Result<(), String> {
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
        let mut found = self.kv.read_prefix(prefix).await?;
        for (key, value) in &self.written {
            if !key.starts_with(prefix) {
                continue;
            }
            match value {
                Some(value) => {
                    found.insert(key.clone(), value.clone());
                }
                None => {
                    found.remove(key);
                }
            }
        }
        Ok(found.into_iter().take(MAX_LIST_ROWS).collect())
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
            match value {
                Some(value) => {
                    sqlx::query(
                        "INSERT INTO kv (key, value) VALUES (?, ?) \
                         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                    )
                    .bind(key)
                    .bind(value.to_string())
                    .execute(&mut *tx)
                    .await
                    .map_err(fail)?;
                }
                None => {
                    sqlx::query("DELETE FROM kv WHERE key = ?")
                        .bind(key)
                        .execute(&mut *tx)
                        .await
                        .map_err(fail)?;
                }
            }
        }
        self.kv.fuse.take()?;
        tx.commit().await.map_err(fail)?;
        self.written.clear();
        if let Some(changed) = &self.kv.changed {
            changed();
        }
        Ok(())
    }

    /// Writes what the hook wrote, in one transaction.
    pub async fn commit(mut self) -> Result<(), String> {
        self.flush().await
    }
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
    /// By plugin, the projects its folder held when first looked at:
    /// what it gets since is opened here, so a job that asks each second
    /// reads the folder once.
    on_disk: RwLock<HashMap<String, Vec<String>>>,
    fuse: Option<Arc<Fuse>>,
    changed: Option<Changed>,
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
                Ok::<Arc<Kv>, String>(Arc::new(
                    kv.with_changed(self.changed.clone()),
                ))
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
}

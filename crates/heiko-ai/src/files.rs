//! Files only their owner may read: credentials, keys, tokens, and shared
//! filesystem-safe account identifiers and per-account file locks.

#[cfg(unix)]
pub mod confined;

use std::{
    fmt,
    fs,
    future::Future,
    io::{self, Write as _},
    marker::PhantomData,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};

/// Resolves heiko's user config directory (`$XDG_CONFIG_HOME/heiko` when set to
/// an absolute path, otherwise `~/.config/heiko`).
pub fn default_config_dir() -> Option<PathBuf> {
    use etcetera::BaseStrategy as _;
    let config = etcetera::base_strategy::Xdg::new()
        .map(|xdg| xdg.config_dir())
        .ok()
        .or_else(|| {
            std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        })?;
    Some(config.join("heiko"))
}

/// Runtime data has its own generation. Startup recovery only owns the
/// current store, checkout directories and plugin state. Credentials and
/// preferences stay in the independent user config directory.
pub const DATA_ROOT: &str = "heiko/v2";

/// The application and package installer must resolve the same directory.
/// A missing home never grants access to the current working directory.
pub fn default_data_dir() -> Option<PathBuf> {
    use etcetera::BaseStrategy as _;
    let base = etcetera::base_strategy::Xdg::new()
        .map(|xdg| xdg.data_dir())
        .ok()
        .or_else(|| std::env::var_os("XDG_DATA_HOME").map(PathBuf::from))?;
    base.is_absolute().then(|| base.join(DATA_ROOT))
}

/// A saved account's stable, filesystem-safe identifier (`[A-Za-z0-9_-]+`).
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(try_from = "String")]
pub struct AccountId(String);

impl TryFrom<String> for AccountId {
    type Error = &'static str;

    fn try_from(id: String) -> Result<Self, Self::Error> {
        if id.is_empty()
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return Err("invalid account identifier");
        }
        Ok(Self(id))
    }
}

impl AccountId {
    /// Derives a collision-resistant filename-safe id from an OAuth `client_id`
    /// and validated OIDC `subject` (ChatGPT registrations).
    pub fn new(client_id: &str, subject: &str) -> Self {
        let client: String = client_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .take(64)
            .collect();
        let subject_hex = hex_digest_prefix(subject, 6);
        Self(format!("{client}-{subject_hex}"))
    }

    /// Derives a collision-resistant filename-safe id from a Google OIDC `sub`.
    pub fn from_subject(subject: &str) -> Self {
        Self(format!("google-{}", hex_digest_prefix(subject, 12)))
    }

    /// Derives a deterministic filename-safe hex digest id from `seed`.
    pub fn from_seed(seed: &str) -> Self {
        Self(hex_digest_prefix(seed, 12))
    }

    /// Accept surrounding whitespace in a text field or active-account file.
    pub fn parse(text: &str) -> Option<Self> {
        text.trim().to_owned().try_into().ok()
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for AccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

fn hex_digest_prefix(input: &str, bytes: usize) -> String {
    let digest = Sha256::digest(input.as_bytes());
    hex::encode(&digest[..bytes])
}

/// What a saved sign-in tells whoever lists the accounts. The record
/// itself (tokens, keys) stays its provider's own.
pub trait SavedAccount {
    fn id(&self) -> AccountId;

    /// The name the person knows the account by.
    fn label(&self) -> &str;

    /// Whether the record still holds what a request needs.
    fn is_signed_in(&self) -> bool;
}

/// Generates the standard `AccountStore` implementation for a thin
/// `DirAccountStore<Record>` wrapper, delegating `at`, `load_async`,
/// `active_async`, and `set_active` while applying a caller-supplied sort
/// order to `accounts()`.
macro_rules! impl_dir_account_store {
    ($store:ty, $record:ty, $error:ty, sort = $sort:expr $(,)?) => {
        impl crate::files::AccountStore for $store {
            type Record = $record;
            type Error = $error;

            fn at(root: impl Into<std::path::PathBuf>) -> Self {
                Self {
                    inner: crate::files::DirAccountStore::at(root),
                }
            }

            async fn accounts(&self) -> Result<Vec<$record>, $error> {
                let mut records = self.inner.accounts().await?;
                let sort: fn(&$record, &$record) -> std::cmp::Ordering = $sort;
                records.sort_by(sort);
                Ok(records)
            }

            async fn load_async(
                &self,
                id: &crate::files::AccountId,
            ) -> Result<Option<$record>, $error> {
                Ok(self.inner.load_async(id).await?)
            }

            async fn active_async(
                &self,
            ) -> Result<Option<crate::files::AccountId>, $error> {
                Ok(self.inner.active_async().await?)
            }

            async fn set_active(
                &self,
                id: &crate::files::AccountId,
            ) -> Result<(), $error> {
                Ok(self.inner.set_active(id).await?)
            }
        }
    };
}
pub(crate) use impl_dir_account_store;

/// A provider's saved sign-ins in one folder, and which of them is in
/// use: what an account list and an account switch ask of a store.
/// Saving, removing and signing out stay each provider's own.
pub trait AccountStore: Sized + Send + Sync {
    type Record: SavedAccount + Send;
    type Error: fmt::Display + Send;

    /// The store kept in `root`. Makes nothing on disk.
    fn at(root: impl Into<PathBuf>) -> Self;

    /// Every saved account, in the provider's own order.
    fn accounts(
        &self,
    ) -> impl Future<Output = Result<Vec<Self::Record>, Self::Error>> + Send;

    /// The record saved for `id`, or `None` when there is none.
    fn load_async(
        &self,
        id: &AccountId,
    ) -> impl Future<Output = Result<Option<Self::Record>, Self::Error>> + Send;

    /// The account in use, if one is set and its id is valid.
    fn active_async(
        &self,
    ) -> impl Future<Output = Result<Option<AccountId>, Self::Error>> + Send;

    /// Makes `id` the account in use.
    fn set_active(
        &self,
        id: &AccountId,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;
}

/// Errors from [`DirAccountStore`].
#[derive(Debug, thiserror::Error)]
pub enum DirStoreError {
    #[error("storage error at {}: {error}", path.display())]
    Io { path: PathBuf, error: io::Error },
    #[error("corrupt record at {}: {error}", path.display())]
    Corrupt {
        path: PathBuf,
        error: serde_json::Error,
    },
}

impl From<DirStoreError> for io::Error {
    fn from(err: DirStoreError) -> Self {
        match err {
            DirStoreError::Io { error, .. } => error,
            DirStoreError::Corrupt { error, .. } => {
                io::Error::new(io::ErrorKind::InvalidData, error)
            }
        }
    }
}

/// Directory-backed JSON account store:
///
/// ```text
/// <root>/                    0700
///   active                   active account id (atomic 0600)
///   accounts/<id>.json       one SavedAccount record (atomic 0600)
///   accounts/<id>.lock       per-account flock
/// ```
pub struct DirAccountStore<R> {
    root: PathBuf,
    _record: PhantomData<fn() -> R>,
}

impl<R> fmt::Debug for DirAccountStore<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DirAccountStore")
            .field("root", &self.root)
            .finish()
    }
}

impl<R> Clone for DirAccountStore<R> {
    fn clone(&self) -> Self {
        Self {
            root: self.root.clone(),
            _record: PhantomData,
        }
    }
}

impl<R> DirAccountStore<R> {
    /// Handle pointing at `root` without touching disk.
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            _record: PhantomData,
        }
    }

    /// Creates `root` and `root/accounts` with `0700` permissions.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, DirStoreError> {
        let store = Self::at(root);
        create_private_dir(&store.root).map_err(|error| DirStoreError::Io {
            path: store.root.clone(),
            error,
        })?;
        let accounts = store.accounts_dir();
        create_private_dir(&accounts).map_err(|error| DirStoreError::Io {
            path: accounts,
            error,
        })?;
        Ok(store)
    }

    /// Async counterpart to [`Self::open`].
    pub async fn open_async(
        root: impl Into<PathBuf>,
    ) -> Result<Self, DirStoreError> {
        let store = Self::at(root);
        create_private_dir_async(&store.root)
            .await
            .map_err(|error| DirStoreError::Io {
                path: store.root.clone(),
                error,
            })?;
        let accounts = store.accounts_dir();
        create_private_dir_async(&accounts).await.map_err(|error| {
            DirStoreError::Io {
                path: accounts,
                error,
            }
        })?;
        Ok(store)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn accounts_dir(&self) -> PathBuf {
        self.root.join("accounts")
    }

    pub fn account_path(&self, id: &AccountId) -> PathBuf {
        self.accounts_dir().join(format!("{}.json", id.as_str()))
    }

    pub fn active_path(&self) -> PathBuf {
        self.root.join("active")
    }

    pub fn lock_path(&self, id: &AccountId) -> PathBuf {
        self.accounts_dir().join(format!("{}.lock", id.as_str()))
    }

    /// Acquires the per-account OS lock file until the returned guard drops.
    pub async fn lock(
        &self,
        id: &AccountId,
    ) -> Result<AccountLock, DirStoreError> {
        let path = self.lock_path(id);
        AccountLock::acquire(&path)
            .await
            .map_err(|error| DirStoreError::Io { path, error })
    }

    /// Removes the record file for `id` if it exists.
    pub async fn remove(&self, id: &AccountId) -> Result<(), DirStoreError> {
        let path = self.account_path(id);
        remove_if_exists_async(&path)
            .await
            .map_err(|error| DirStoreError::Io { path, error })
    }

    /// Synchronously returns the active account id, if set and valid.
    pub fn active(&self) -> Result<Option<AccountId>, DirStoreError> {
        let path = self.active_path();
        let text = ignore_not_found(fs::read_to_string(&path))
            .map_err(|error| DirStoreError::Io { path, error })?;
        Ok(text.as_deref().and_then(AccountId::parse))
    }

    /// Async counterpart to [`Self::active`].
    pub async fn active_async(
        &self,
    ) -> Result<Option<AccountId>, DirStoreError> {
        let path = self.active_path();
        let text = ignore_not_found(tokio::fs::read_to_string(&path).await)
            .map_err(|error| DirStoreError::Io { path, error })?;
        Ok(text.as_deref().and_then(AccountId::parse))
    }

    /// Atomically writes `id` to the active file.
    pub async fn set_active(
        &self,
        id: &AccountId,
    ) -> Result<(), DirStoreError> {
        let path = self.active_path();
        write_private_async(&path, id.as_str().as_bytes())
            .await
            .map_err(|error| DirStoreError::Io { path, error })
    }

    /// Clears the active account marker.
    pub async fn clear_active(&self) -> Result<(), DirStoreError> {
        let path = self.active_path();
        remove_if_exists_async(&path)
            .await
            .map_err(|error| DirStoreError::Io { path, error })
    }
}

impl<R: SavedAccount + Serialize> DirAccountStore<R> {
    /// Atomically writes `record` to `accounts/<id>.json` with `0600` perms.
    pub async fn save(&self, record: &R) -> Result<(), DirStoreError> {
        let path = self.account_path(&record.id());
        let bytes = serde_json::to_vec_pretty(record).map_err(|error| {
            DirStoreError::Corrupt {
                path: path.clone(),
                error,
            }
        })?;
        write_private_async(&path, &bytes)
            .await
            .map_err(|error| DirStoreError::Io { path, error })
    }
}

impl<R: SavedAccount + DeserializeOwned> DirAccountStore<R> {
    /// Load the account named by `id`, or `None` if absent.
    pub fn load(&self, id: &AccountId) -> Result<Option<R>, DirStoreError> {
        let path = self.account_path(id);
        Self::decode(id, fs::read(&path), path)
    }

    /// Async counterpart to [`Self::load`].
    pub async fn load_async(
        &self,
        id: &AccountId,
    ) -> Result<Option<R>, DirStoreError> {
        let path = self.account_path(id);
        Self::decode(id, tokio::fs::read(&path).await, path)
    }

    fn decode(
        id: &AccountId,
        read: io::Result<Vec<u8>>,
        path: PathBuf,
    ) -> Result<Option<R>, DirStoreError> {
        let Some(bytes) =
            ignore_not_found(read).map_err(|error| DirStoreError::Io {
                path: path.clone(),
                error,
            })?
        else {
            return Ok(None);
        };
        serde_json::from_slice::<R>(&bytes)
            .and_then(|record| {
                if record.id() != *id {
                    return Err(serde::de::Error::custom(
                        "account does not match its filename",
                    ));
                }
                Ok(Some(record))
            })
            .map_err(|error| DirStoreError::Corrupt { path, error })
    }

    /// Loads every valid `accounts/<id>.json` record (returns empty if the
    /// directory does not exist yet).
    pub async fn accounts(&self) -> Result<Vec<R>, DirStoreError> {
        let dir = self.accounts_dir();
        let Some(mut entries) = ignore_not_found(
            tokio::fs::read_dir(&dir).await,
        )
        .map_err(|error| DirStoreError::Io {
            path: dir.clone(),
            error,
        })?
        else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        while let Some(entry) =
            entries
                .next_entry()
                .await
                .map_err(|error| DirStoreError::Io {
                    path: dir.clone(),
                    error,
                })?
        {
            let path = entry.path();
            let id = path
                .extension()
                .is_some_and(|ext| ext == "json")
                .then(|| path.file_stem()?.to_str().and_then(AccountId::parse))
                .flatten();
            if let Some(id) = id
                && let Some(record) = self.load_async(&id).await?
            {
                out.push(record);
            }
        }
        Ok(out)
    }
}

impl<R: SavedAccount + DeserializeOwned + Send + Sync> AccountStore
    for DirAccountStore<R>
{
    type Record = R;
    type Error = DirStoreError;

    fn at(root: impl Into<PathBuf>) -> Self {
        Self::at(root)
    }

    async fn accounts(&self) -> Result<Vec<R>, DirStoreError> {
        let mut out = self.accounts().await?;
        out.sort_by(|a, b| a.label().cmp(b.label()));
        Ok(out)
    }

    async fn load_async(
        &self,
        id: &AccountId,
    ) -> Result<Option<R>, DirStoreError> {
        self.load_async(id).await
    }

    async fn active_async(&self) -> Result<Option<AccountId>, DirStoreError> {
        self.active_async().await
    }

    async fn set_active(&self, id: &AccountId) -> Result<(), DirStoreError> {
        self.set_active(id).await
    }
}

/// An account's lock file, locked via OS `flock`; dropping it unlocks.
#[derive(Debug)]
pub struct AccountLock {
    _file: fs::File,
}

impl AccountLock {
    /// Opens (creating `0600` owner-only if missing) and locks `path`.
    ///
    /// Uses `try_lock` + async sleep rather than blocking a `spawn_blocking`
    /// thread in `flock`, because account locks are held across network token
    /// refreshes and blocking OS threads would starve Tokio's blocking pool.
    pub async fn acquire(path: &Path) -> io::Result<Self> {
        if let Some(parent) = path.parent() {
            create_private_dir_async(parent).await?;
        }
        let mut options = tokio::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        options.mode(0o600);
        let file = options.open(path).await?.into_std().await;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { _file: file }),
                Err(fs::TryLockError::WouldBlock) => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(fs::TryLockError::Error(error)) => return Err(error),
            }
        }
    }
}

/// Creates `dir` and its missing parents, each readable by its owner
/// only (0700).
pub fn create_private_dir(dir: &Path) -> io::Result<()> {
    if dir.as_os_str().is_empty() || dir.is_dir() {
        return Ok(());
    }
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// Options that create files readable by their owner only (0600).
pub fn private_options() -> fs::OpenOptions {
    let mut options = fs::OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
}

/// Writes `bytes` to a new owner-only `NamedTempFile` beside `path`, creating
/// the directory owner-only too, and syncs it to disk before returning.
fn stage_private(
    path: &Path,
    bytes: &[u8],
) -> io::Result<tempfile::NamedTempFile> {
    let dir = path.parent().unwrap_or(Path::new("."));
    create_private_dir(dir)?;
    let prefix = path
        .file_name()
        .map(|name| format!(".{}.", name.to_string_lossy()))
        .unwrap_or_else(|| ".".to_owned());
    let mut temp = tempfile::Builder::new()
        .prefix(&prefix)
        .suffix(".tmp")
        .tempfile_in(dir)?;
    temp.as_file_mut().write_all(bytes)?;
    temp.as_file().sync_all()?;
    Ok(temp)
}

/// Writes `bytes` to a new owner-only file beside `path`, creating the
/// directory owner-only too, and returns where.
pub fn write_private_temp(path: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    let (_, temp_path) =
        stage_private(path, bytes)?.keep().map_err(|e| e.error)?;
    Ok(temp_path)
}

/// Replaces `path` with `bytes` in one rename, owner-only: a crash never
/// leaves half a file, and no one else ever reads it.
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    stage_private(path, bytes)?
        .persist(path)
        .map(|_| ())
        .map_err(|e| e.error)
}

/// Creates `dir` and its missing parents asynchronously, each readable by
/// its owner only (0700).
pub async fn create_private_dir_async(dir: &Path) -> io::Result<()> {
    if dir.as_os_str().is_empty()
        || tokio::fs::metadata(dir)
            .await
            .is_ok_and(|meta| meta.is_dir())
    {
        return Ok(());
    }
    let mut builder = tokio::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(dir).await
}

async fn run_write_blocking<T: Send + 'static>(
    path: &Path,
    bytes: &[u8],
    f: fn(&Path, &[u8]) -> io::Result<T>,
) -> io::Result<T> {
    let path = path.to_path_buf();
    let bytes = bytes.to_vec();
    tokio::task::spawn_blocking(move || f(&path, &bytes))
        .await
        .map_err(io::Error::other)?
}

/// Writes `bytes` asynchronously to a new owner-only file beside `path`,
/// creating the directory owner-only too, and returns where.
pub async fn write_private_temp_async(
    path: &Path,
    bytes: &[u8],
) -> io::Result<PathBuf> {
    run_write_blocking(path, bytes, write_private_temp).await
}

/// [`write_private`] on Tokio's blocking pool, for async code (ADR 0028):
/// the new contents go to an owner-only file beside `path`, which then
/// takes its place, so a reader sees the old contents or the new ones.
pub async fn write_private_async(path: &Path, bytes: &[u8]) -> io::Result<()> {
    run_write_blocking(path, bytes, write_private).await
}

pub(crate) fn ignore_not_found<T>(
    result: io::Result<T>,
) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

pub(crate) async fn remove_if_exists_async(path: &Path) -> io::Result<()> {
    ignore_not_found(tokio::fs::remove_file(path).await).map(|_| ())
}

/// Companion backup path `<file>.corrupt` beside `path`.
fn corrupt_backup_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(std::ffi::OsStr::to_os_string)
        .unwrap_or_else(|| std::ffi::OsString::from("state"));
    name.push(".corrupt");
    path.with_file_name(name)
}

fn log_corrupt_backup(path: &Path, reason: &dyn fmt::Display) -> PathBuf {
    let backup = corrupt_backup_path(path);
    eprintln!(
        "heiko: corrupt state file {} ({reason}); backing up to {}",
        path.display(),
        backup.display()
    );
    backup
}

/// Logs a decode failure for persisted state at `path` and moves it aside to
/// `<path>.corrupt` so startup recovers cleanly without silently destroying
/// forensic data.
pub fn backup_corrupt(path: &Path, reason: &dyn std::fmt::Display) {
    let backup = log_corrupt_backup(path, reason);
    let _ = fs::rename(path, &backup);
}

/// Async counterpart to [`backup_corrupt`] (ADR 0028).
pub async fn backup_corrupt_async(
    path: &Path,
    reason: &(dyn std::fmt::Display + Sync),
) {
    let backup = log_corrupt_backup(path, reason);
    let _ = tokio::fs::rename(path, &backup).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_account_ids_must_be_canonical_filename_components() {
        for invalid in [
            "", " user", "user/", ".", "..", "me\\you", "a.b", "a b", "user\n",
        ] {
            let wire = serde_json::json!(invalid);
            assert!(serde_json::from_value::<AccountId>(wire).is_err());
        }
        let valid = AccountId::parse("  Client_0-1\n").unwrap();
        assert_eq!(serde_json::to_string(&valid).unwrap(), r#""Client_0-1""#);
    }

    #[test]
    fn a_record_cannot_be_loaded_under_another_account() {
        heiko_testing::block_on_io(async {
            let dir = tempfile::tempdir().unwrap();
            let store =
            DirAccountStore::<crate::openrouter::AccountRecord>::open_async(
                dir.path(),
            )
            .await
            .unwrap();
            let expected = AccountId::from_seed("expected");
            let record = crate::openrouter::AccountRecord {
                id: AccountId::from_seed("different"),
                label: "other".into(),
                api_key: "test".into(),
                user_id: None,
            };
            store.save(&record).await.unwrap();
            assert_eq!(store.load(&record.id).unwrap().as_ref(), Some(&record));
            tokio::fs::rename(
                store.account_path(&record.id),
                store.account_path(&expected),
            )
            .await
            .unwrap();
            assert!(matches!(
                store.load(&expected),
                Err(DirStoreError::Corrupt { .. })
            ));
            assert!(matches!(
                store.load_async(&expected).await,
                Err(DirStoreError::Corrupt { .. })
            ));
        });
    }

    #[test]
    fn backup_corrupt_renames_unreadable_file_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.cbor");
        fs::write(&path, b"not valid cbor").unwrap();
        backup_corrupt(&path, &"bad header");
        assert!(!path.exists());
        let backup = dir.path().join("state.cbor.corrupt");
        assert_eq!(fs::read(&backup).unwrap(), b"not valid cbor");
    }
}

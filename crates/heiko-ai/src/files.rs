//! Files only their owner may read: credentials, keys, tokens, and shared
//! filesystem-safe account identifiers and per-account file locks.

use std::{
    fmt,
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};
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

/// A saved account's stable, filesystem-safe identifier (`[A-Za-z0-9_-]+`).
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct AccountId(String);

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

    /// Parses an id from user input or disk; rejects path separators, dots,
    /// whitespace, and empty strings.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        (!text.is_empty()
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
        .then(|| Self(text.to_owned()))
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
    let mut hex = String::with_capacity(bytes * 2);
    for byte in &digest[..bytes] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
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

/// Writes `bytes` asynchronously to a new owner-only file beside `path`,
/// creating the directory owner-only too, and returns where.
pub async fn write_private_temp_async(
    path: &Path,
    bytes: &[u8],
) -> io::Result<PathBuf> {
    let path = path.to_path_buf();
    let bytes = bytes.to_vec();
    tokio::task::spawn_blocking(move || write_private_temp(&path, &bytes))
        .await
        .map_err(io::Error::other)?
}

/// [`write_private`] on Tokio's blocking pool, for async code (ADR 0028):
/// the new contents go to an owner-only file beside `path`, which then
/// takes its place, so a reader sees the old contents or the new ones.
pub async fn write_private_async(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let path = path.to_path_buf();
    let bytes = bytes.to_vec();
    tokio::task::spawn_blocking(move || write_private(&path, &bytes))
        .await
        .map_err(io::Error::other)?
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

/// Logs a decode failure for persisted state at `path` and moves it aside to
/// `<path>.corrupt` so startup recovers cleanly without silently destroying
/// forensic data.
pub fn backup_corrupt(path: &Path, reason: &dyn std::fmt::Display) {
    let backup = corrupt_backup_path(path);
    eprintln!(
        "heiko: corrupt state file {} ({reason}); backing up to {}",
        path.display(),
        backup.display()
    );
    let _ = fs::rename(path, &backup);
}

/// Async counterpart to [`backup_corrupt`] (ADR 0028).
pub async fn backup_corrupt_async(
    path: &Path,
    reason: &(dyn std::fmt::Display + Sync),
) {
    let backup = corrupt_backup_path(path);
    eprintln!(
        "heiko: corrupt state file {} ({reason}); backing up to {}",
        path.display(),
        backup.display()
    );
    let _ = tokio::fs::rename(path, &backup).await;
}

#[cfg(test)]
mod tests {
    use super::*;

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

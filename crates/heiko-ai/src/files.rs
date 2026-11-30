//! Files only their owner may read: credentials, keys, tokens.

use std::{
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
};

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

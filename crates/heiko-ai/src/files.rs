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

/// Writes `bytes` to a new owner-only file beside `path`, creating the
/// directory owner-only too, and returns where.
pub fn write_private_temp(path: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    let dir = path.parent().unwrap_or(Path::new("."));
    create_private_dir(dir)?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut suffix = [0u8; 6];
    getrandom::fill(&mut suffix).map_err(io::Error::other)?;
    let suffix: String = suffix.iter().map(|b| format!("{b:02x}")).collect();
    let temp = dir.join(format!(".{name}.{suffix}.tmp"));
    let written = (|| {
        let mut file =
            private_options().write(true).create_new(true).open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    match written {
        Ok(()) => Ok(temp),
        Err(error) => {
            let _ = fs::remove_file(&temp);
            Err(error)
        }
    }
}

/// Replaces `path` with `bytes` in one rename, owner-only: a crash never
/// leaves half a file, and no one else ever reads it.
pub fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp = write_private_temp(path, bytes)?;
    fs::rename(&temp, path).inspect_err(|_| {
        let _ = fs::remove_file(&temp);
    })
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
    use tokio::io::AsyncWriteExt as _;
    let dir = path.parent().unwrap_or(Path::new("."));
    create_private_dir_async(dir).await?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut suffix = [0u8; 6];
    getrandom::fill(&mut suffix).map_err(io::Error::other)?;
    let suffix: String = suffix.iter().map(|b| format!("{b:02x}")).collect();
    let temp = dir.join(format!(".{name}.{suffix}.tmp"));
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let written = async {
        let mut file = options.open(&temp).await?;
        file.write_all(bytes).await?;
        file.sync_all().await
    }
    .await;
    match written {
        Ok(()) => Ok(temp),
        Err(error) => {
            let _ = tokio::fs::remove_file(&temp).await;
            Err(error)
        }
    }
}

/// [`write_private`] through tokio's files, for async code (ADR 0028):
/// the new contents go to an owner-only file beside `path`, which then
/// takes its place, so a reader sees the old contents or the new ones.
pub async fn write_private_async(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let temp = write_private_temp_async(path, bytes).await?;
    if let Err(error) = tokio::fs::rename(&temp, path).await {
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(error);
    }
    Ok(())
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

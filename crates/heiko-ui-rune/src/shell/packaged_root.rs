//! The opt-in bundled root and its launcher-supplied archive.

use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
    bundle::{MAX_BUNDLE_BYTES, Verified},
};

pub const BUNDLE_ENV: &str = "HEIKO_CLIENT_BUNDLE";

pub(super) fn identity() -> ClientContribution {
    ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("heiko-default-root"),
        contribution: ContributionId::new("window"),
    }
}

/// Loads only the absolute archive path supplied by the launcher or explicitly
/// configured by a developer. Its independently supplied digest is alongside it.
pub fn read() -> Result<Verified, String> {
    let path = std::env::var_os(BUNDLE_ENV)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| {
            format!("{BUNDLE_ENV} must be an absolute client bundle path")
        })?;
    read_archive(&path)
}

pub fn read_archive(path: &Path) -> Result<Verified, String> {
    let read = |path: &Path, limit: usize| -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        File::open(path)
            .and_then(|file| {
                file.take(limit as u64 + 1).read_to_end(&mut bytes)
            })
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if bytes.len() > limit {
            return Err(format!("{} exceeds its size limit", path.display()));
        }
        Ok(bytes)
    };
    let expected = read(&path.with_extension("sha256"), 65)?;
    let expected = std::str::from_utf8(&expected)
        .map_err(|_| "invalid client bundle digest")?;
    Verified::verify(&read(path, MAX_BUNDLE_BYTES)?, expected.trim())
}

/// Tries the opt-in root and leaves native recovery active if it fails.
pub fn activate(state: &mut crate::RuneShellState) -> Result<String, String> {
    let result = read().and_then(|archive| {
        state.install_default_luau_root(&archive)?;
        Ok(archive.digest().to_owned())
    });
    state.packaged_root_recovery = result.is_err();
    result
}

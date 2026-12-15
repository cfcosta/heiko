//! The embedded default Luau root and `~/.config/heiko/ui` user override loader.

use std::{
    collections::BTreeMap,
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
pub const UI_DIR_ENV: &str = "HEIKO_UI_DIR";

include!(concat!(env!("OUT_DIR"), "/embedded_client_ui.rs"));

/// Maximum size in bytes of a `.sha256` sidecar (64 hex chars + optional `\n`).
pub const MAX_DIGEST_SIDECAR_BYTES: usize = 65;

pub(super) fn identity() -> ClientContribution {
    ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("heiko-default-root"),
        contribution: ContributionId::new("window"),
    }
}

/// Validates a bounded `.sha256` sidecar payload (at most 65 bytes, 64 ASCII
/// hex digits after stripping a trailing `\n`).
pub fn parse_sha256_sidecar(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() > MAX_DIGEST_SIDECAR_BYTES {
        return Err("invalid client bundle digest".into());
    }
    let digest = std::str::from_utf8(bytes)
        .map_err(|_| "invalid client bundle digest")?
        .trim_end_matches('\n');
    if digest.len() != 64
        || !digest
            .as_bytes()
            .iter()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("invalid client bundle digest".into());
    }
    Ok(digest.to_owned())
}

/// Loads a bounded `(bundle_bytes, sha256_hex)` pair using a caller-supplied
/// bounded reader for the `.sha256` sidecar and `.bundle` archive.
pub fn load_bounded_archive<K>(
    digest_key: K,
    bundle_key: K,
    mut read: impl FnMut(K, usize) -> Result<Vec<u8>, String>,
) -> Result<(Vec<u8>, String), String> {
    let digest =
        parse_sha256_sidecar(&read(digest_key, MAX_DIGEST_SIDECAR_BYTES)?)?;
    let bytes = read(bundle_key, MAX_BUNDLE_BYTES)?;
    if bytes.is_empty() || bytes.len() > MAX_BUNDLE_BYTES {
        return Err("invalid client bundle archive size".into());
    }
    Ok((bytes, digest))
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
    let sha256_path = path.with_extension("sha256");
    let (bytes, expected) =
        load_bounded_archive(sha256_path.as_path(), path, read)?;
    Verified::verify_outer_only(&bytes, &expected)
}

/// Installs a verified default root archive (or marks native recovery active
/// with the failure reason if verification or installation fails) and returns
/// its digest on success.
pub(super) fn activate_verified(
    state: &mut crate::RuneShellState,
    archive: Result<Verified, String>,
) -> Result<String, String> {
    let result = archive.and_then(|archive| {
        state.install_default_luau_root(&archive)?;
        Ok(archive.digest().to_owned())
    });
    match &result {
        Ok(_) => {
            state.packaged_root_recovery = false;
            state.packaged_root_recovery_reason = None;
        }
        Err(reason) => {
            state.packaged_root_recovery = true;
            state.packaged_root_recovery_reason = Some(reason.clone());
        }
    }
    result
}

/// Installs the given Luau module map directly into `state`, recording native
/// recovery state on failure.
pub fn activate_modules(
    state: &mut crate::RuneShellState,
    modules: BTreeMap<String, String>,
) -> Result<String, String> {
    let result = state
        .install_embedded_luau_root(modules)
        .map(|()| "embedded".to_owned());
    match &result {
        Ok(_) => {
            state.packaged_root_recovery = false;
            state.packaged_root_recovery_reason = None;
        }
        Err(reason) => {
            state.packaged_root_recovery = true;
            state.packaged_root_recovery_reason = Some(reason.clone());
        }
    }
    result
}

/// Loads the embedded `client/default/src/*.luau` modules overlaid with any
/// `*.luau` files in `override_dir` (or [`default_user_ui_dir`] when
/// `override_dir` is `None`) and installs them directly into `state`.
pub fn activate_with_override(
    state: &mut crate::RuneShellState,
    override_dir: Option<&Path>,
) -> Result<String, String> {
    let modules = load_client_modules_with_user_override(
        embedded_client_modules(),
        override_dir,
    );
    activate_modules(state, modules)
}

/// Activates the embedded `client/default/src/*.luau` root overlaid with user
/// overrides from `HEIKO_UI_DIR` or `~/.config/heiko/ui/`. Leaves native
/// recovery active if loading fails.
pub fn activate(state: &mut crate::RuneShellState) -> Result<String, String> {
    activate_with_override(state, None)
}

/// Returns the user UI override directory (`HEIKO_UI_DIR` if set and non-empty,
/// otherwise `$XDG_CONFIG_HOME/heiko/ui` or `~/.config/heiko/ui`).
pub fn default_user_ui_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os(UI_DIR_ENV)
        && !dir.is_empty()
    {
        return Some(PathBuf::from(dir));
    }
    heiko_ai::files::default_config_dir().map(|dir| dir.join("ui"))
}

/// Overlays any `*.luau` modules found in `override_dir` (or
/// [`default_user_ui_dir`] when `override_dir` is `None`) on top of `defaults`.
///
/// Missing or unreadable override directories are ignored so shipped modules
/// always load cleanly.
pub fn load_client_modules_with_user_override(
    mut defaults: BTreeMap<String, String>,
    override_dir: Option<&Path>,
) -> BTreeMap<String, String> {
    let resolved = override_dir
        .map(Path::to_path_buf)
        .or_else(default_user_ui_dir);
    let Some(dir) = resolved else {
        return defaults;
    };
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return defaults;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("luau")
            || !path.is_file()
        {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        if let Ok(source) = std::fs::read_to_string(&path) {
            defaults.insert(stem.to_owned(), source);
        }
    }
    defaults
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_sha256_sidecar_accepts_64_hex_with_optional_newline() {
        let hex = "a1b2c3d4".repeat(8);
        assert_eq!(parse_sha256_sidecar(hex.as_bytes()).unwrap(), hex);
        assert_eq!(
            parse_sha256_sidecar(format!("{hex}\n").as_bytes()).unwrap(),
            hex
        );
    }

    #[test]
    fn parse_sha256_sidecar_rejects_malformed_or_oversized_inputs() {
        let hex = "a".repeat(64);
        assert!(parse_sha256_sidecar(b"").is_err());
        assert!(parse_sha256_sidecar(b"short").is_err());
        assert!(parse_sha256_sidecar(format!("{hex}\n\n").as_bytes()).is_err());
        assert!(parse_sha256_sidecar(&[b'g'; 64]).is_err());
        assert!(parse_sha256_sidecar(&[0xff; 64]).is_err());
    }

    #[test]
    fn load_bounded_archive_enforces_digest_and_bundle_bounds() {
        let digest = format!("{}\n", "0".repeat(64));
        let (bytes, parsed) = load_bounded_archive(
            "default.sha256",
            "default.bundle",
            |key, limit| match key {
                "default.sha256" => {
                    assert_eq!(limit, MAX_DIGEST_SIDECAR_BYTES);
                    Ok(digest.as_bytes().to_vec())
                }
                "default.bundle" => {
                    assert_eq!(limit, MAX_BUNDLE_BYTES);
                    Ok(b"bundle".to_vec())
                }
                other => panic!("unexpected key {other}"),
            },
        )
        .unwrap();
        assert_eq!(bytes, b"bundle");
        assert_eq!(parsed, digest.trim());

        let empty_err = load_bounded_archive("d", "b", |key, _| match key {
            "d" => Ok(digest.as_bytes().to_vec()),
            _ => Ok(Vec::new()),
        })
        .unwrap_err();
        assert!(empty_err.contains("archive size"));

        let oversized_err =
            load_bounded_archive("d", "b", |key, _| match key {
                "d" => Ok(digest.as_bytes().to_vec()),
                _ => Ok(vec![1; MAX_BUNDLE_BYTES + 1]),
            })
            .unwrap_err();
        assert!(oversized_err.contains("archive size"));
    }

    #[test]
    fn load_client_modules_with_user_override_overlays_luau_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("client.luau"), "-- custom client")
            .unwrap();
        std::fs::write(dir.path().join("extra.luau"), "-- extra module")
            .unwrap();
        std::fs::write(dir.path().join("notes.txt"), "ignored").unwrap();
        std::fs::create_dir(dir.path().join("nested.luau")).unwrap();

        let defaults = BTreeMap::from([
            ("client".into(), "-- default client".into()),
            ("sidebar".into(), "-- default sidebar".into()),
        ]);
        let merged = load_client_modules_with_user_override(
            defaults.clone(),
            Some(dir.path()),
        );
        assert_eq!(
            merged.get("client").map(String::as_str),
            Some("-- custom client")
        );
        assert_eq!(
            merged.get("sidebar").map(String::as_str),
            Some("-- default sidebar")
        );
        assert_eq!(
            merged.get("extra").map(String::as_str),
            Some("-- extra module")
        );
        assert!(!merged.contains_key("notes"));
        assert!(!merged.contains_key("nested"));

        let missing = dir.path().join("does-not-exist");
        assert_eq!(
            load_client_modules_with_user_override(
                defaults.clone(),
                Some(&missing)
            ),
            defaults
        );
    }

    #[test]
    fn packaged_root_boots_embedded_default_without_bundle_env() {
        assert!(
            std::env::var_os(BUNDLE_ENV).is_none(),
            "{BUNDLE_ENV} should not be required to boot the embedded root"
        );
        let empty = tempfile::tempdir().unwrap();
        let mut state = crate::RuneShellState::sample();
        let source =
            activate_with_override(&mut state, Some(empty.path())).unwrap();
        assert_eq!(source, "embedded");
        assert_eq!(
            state.selected_root(),
            crate::shell::root::Choice::Installed(identity())
        );
        assert!(!state.packaged_root_recovery());
        assert_eq!(state.packaged_root_recovery_reason(), None);

        let runner = crate::RuneScreenRunner::new(state, (1280.0, 800.0));
        assert!(runner.elements().iter().any(|el| {
            !el.exiting && el.key.as_deref() == Some("luau-window-root")
        }));
    }

    #[test]
    fn packaged_root_user_override_replaces_embedded_default_module() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("layout.luau"),
            r#"
local ui = require("heiko").ui
return {
    render = function()
        return ui.text("custom user override layout")
    end,
}
"#,
        )
        .unwrap();

        let mut state = crate::RuneShellState::sample();
        let source =
            activate_with_override(&mut state, Some(dir.path())).unwrap();
        assert_eq!(source, "embedded");
        assert!(!state.packaged_root_recovery());

        let runner = crate::RuneScreenRunner::new(state, (1280.0, 800.0));
        let elements = runner.elements();
        assert!(elements.iter().any(|el| {
            !el.exiting && el.key.as_deref() == Some("luau-window-root")
        }));
        assert!(elements.iter().any(|el| {
            !el.exiting
                && el.text.as_deref() == Some("custom user override layout")
        }));

        // A broken user override fails cleanly into recovery mode.
        std::fs::write(
            dir.path().join("layout.luau"),
            "error('broken user override')",
        )
        .unwrap();
        let mut broken_state = crate::RuneShellState::sample();
        let err = activate_with_override(&mut broken_state, Some(dir.path()))
            .unwrap_err();
        assert!(!err.is_empty());
        assert!(broken_state.packaged_root_recovery());
        assert!(broken_state.packaged_root_recovery_reason().is_some());
    }
}

//! Discovery of a local Chromium-based browser binary.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};

/// Environment variable overriding browser binary discovery.
pub const BROWSER_BIN_ENV: &str = "HEIKO_BROWSER_BIN";

/// Executable names searched on `PATH` in priority order.
const CANDIDATE_NAMES: &[&str] = &[
    "chromium",
    "chromium-browser",
    "google-chrome",
    "google-chrome-stable",
    "brave",
    "brave-browser",
];

/// Standard macOS `.app` bundle binary paths checked as a fallback.
const MACOS_APP_PATHS: &[&str] = &[
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
    "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
    "/Applications/Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary",
    "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
];

/// Finds a Chromium-based browser binary.
///
/// Resolution order:
/// 1. Explicit `configured` path or command name (errors if set but not found).
/// 2. `HEIKO_BROWSER_BIN` environment variable (errors if set but not found).
/// 3. `PATH` lookup for `chromium`, `chromium-browser`, `google-chrome`,
///    `google-chrome-stable`, `brave`, `brave-browser`.
/// 4. Standard macOS `.app` bundle paths.
pub fn find_browser_binary(
    configured: Option<&str>,
) -> anyhow::Result<PathBuf> {
    let env_bin = std::env::var(BROWSER_BIN_ENV).ok();
    find_browser_binary_with_env(configured, env_bin.as_deref())
}

fn find_browser_binary_with_env(
    configured: Option<&str>,
    env_bin: Option<&str>,
) -> anyhow::Result<PathBuf> {
    if let Some(explicit) = configured.map(str::trim).filter(|s| !s.is_empty())
    {
        return resolve_explicit(explicit).with_context(|| {
            format!("configured browser binary not found: {explicit}")
        });
    }

    if let Some(from_env) = env_bin.map(str::trim).filter(|s| !s.is_empty()) {
        return resolve_explicit(from_env).with_context(|| {
            format!("{BROWSER_BIN_ENV} binary not found: {from_env}")
        });
    }

    for name in CANDIDATE_NAMES {
        if let Ok(path) = which::which(name) {
            return Ok(path);
        }
    }

    for app_path in MACOS_APP_PATHS {
        let path = Path::new(app_path);
        if path.is_file() {
            return Ok(path.to_path_buf());
        }
    }

    bail!(
        "no Chromium-based browser found on PATH ({}) or standard macOS app paths; \
         set {BROWSER_BIN_ENV} or configure the browser binary path",
        CANDIDATE_NAMES.join(", ")
    );
}

fn resolve_explicit(candidate: &str) -> anyhow::Result<PathBuf> {
    let path = Path::new(candidate);
    if path.is_file() {
        return Ok(path.to_path_buf());
    }
    if let Ok(found) = which::which(candidate) {
        return Ok(found);
    }
    bail!("binary does not exist and was not found on PATH: {candidate}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_override_returns_existing_file() {
        let dir = tempfile::tempdir().expect("create tempdir");
        let fake_bin = dir.path().join("fake-chromium");
        std::fs::write(&fake_bin, b"#!/bin/sh\n").expect("write fake binary");

        let found =
            find_browser_binary(Some(fake_bin.to_str().expect("utf8 path")))
                .expect("should resolve explicit binary");
        assert_eq!(found, fake_bin);
    }

    #[test]
    fn explicit_override_missing_path_errors() {
        let dir = tempfile::tempdir().expect("create tempdir");
        let missing = dir.path().join("does-not-exist-chromium");

        let err =
            find_browser_binary(Some(missing.to_str().expect("utf8 path")))
                .expect_err("missing explicit path should fail");
        assert!(
            err.to_string()
                .contains("configured browser binary not found"),
            "unexpected error: {err:#}"
        );
    }

    #[test]
    fn explicit_configured_takes_precedence_over_env() {
        let dir = tempfile::tempdir().expect("create tempdir");
        let configured_bin = dir.path().join("configured-chrome");
        let env_bin = dir.path().join("env-chrome");
        std::fs::write(&configured_bin, b"").expect("write configured bin");
        std::fs::write(&env_bin, b"").expect("write env bin");

        let found = find_browser_binary_with_env(
            Some(configured_bin.to_str().expect("utf8")),
            Some(env_bin.to_str().expect("utf8")),
        )
        .expect("should prefer configured over env");
        assert_eq!(found, configured_bin);
    }

    #[test]
    fn env_override_used_when_configured_is_empty() {
        let dir = tempfile::tempdir().expect("create tempdir");
        let env_bin = dir.path().join("env-chrome");
        std::fs::write(&env_bin, b"").expect("write env bin");

        let found = find_browser_binary_with_env(
            Some("   "),
            Some(env_bin.to_str().expect("utf8")),
        )
        .expect("should fall back to env when configured is blank");
        assert_eq!(found, env_bin);
    }

    #[test]
    fn env_override_missing_path_errors() {
        let dir = tempfile::tempdir().expect("create tempdir");
        let missing = dir.path().join("missing-env-chrome");

        let err = find_browser_binary_with_env(
            None,
            Some(missing.to_str().expect("utf8")),
        )
        .expect_err("missing env path should fail");
        assert!(
            err.to_string().contains(BROWSER_BIN_ENV),
            "unexpected error: {err:#}"
        );
    }
}

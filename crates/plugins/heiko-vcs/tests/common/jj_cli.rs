//! The jj CLI the differential tests compare heiko with: the one of
//! jj-lib's own version, since another reads config and revsets by
//! other rules. The dev shell pins it in `HEIKO_TEST_JJ` (`flake.nix`),
//! leaving the `jj` on `PATH` the person's own.

use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

/// What `jj --version` prints for jj-lib's version, from `Cargo.lock`.
const VERSION: &str = "jj 0.47.0";

/// The jj CLI at jj-lib's version, by its full path, since some tests
/// run it with no `PATH`: `HEIKO_TEST_JJ` when it is set, else the `jj`
/// on `PATH` when it is that version, else none, and the caller says it
/// did not compare. A `HEIKO_TEST_JJ` that is not that version fails the
/// test: the pin and jj-lib must move together.
pub fn matching_jj() -> Option<PathBuf> {
    if let Some(pinned) = std::env::var_os("HEIKO_TEST_JJ") {
        let pinned = PathBuf::from(pinned);
        let version = version(&pinned);
        assert_eq!(
            version.as_deref(),
            Some(VERSION),
            "HEIKO_TEST_JJ ({}) is not jj-lib's version",
            pinned.display()
        );
        return Some(pinned);
    }
    let jj = std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join("jj"))
        .find(|path| path.is_file())?;
    (version(&jj).as_deref() == Some(VERSION)).then_some(jj)
}

/// What `jj --version` prints, trimmed.
fn version(jj: &Path) -> Option<String> {
    let output = Command::new(jj).arg("--version").output().ok()?;
    Some(String::from_utf8(output.stdout).ok()?.trim().to_owned())
}

/// Runs `jj` in `dir` with an isolated `HOME` and `XDG_CONFIG_HOME` and
/// no other variables of this process except `PATH`.
#[allow(dead_code)]
pub fn run_isolated_output(
    jj: &Path,
    home: &Path,
    config: &Path,
    dir: &Path,
    args: &[&str],
) -> Output {
    Command::new(jj)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("JJ_USER", "Person")
        .env("JJ_EMAIL", "person@localhost")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("jj runs")
}

/// Like [`run_isolated_output`], asserting success and returning stdout.
#[allow(dead_code)]
pub fn run_isolated(
    jj: &Path,
    home: &Path,
    config: &Path,
    dir: &Path,
    args: &[&str],
) -> String {
    let output = run_isolated_output(jj, home, config, dir, args);
    assert!(
        output.status.success(),
        "jj {args:?} in {dir:?}: {output:?}"
    );
    String::from_utf8(output.stdout).unwrap()
}

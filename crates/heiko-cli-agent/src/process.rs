//! Subprocess detection, probing, and cancel-safe NDJSON line streaming.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Command,
};
use tokio_util::sync::CancellationToken;

/// Maximum bytes of stderr retained for diagnostics on failure.
const MAX_STDERR_BYTES: usize = 16 * 1024;

/// Result of probing a CLI binary on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BinaryProbe {
    /// Executable was resolved and answered `--version`.
    Ready {
        path: PathBuf,
        version: Option<String>,
    },
    /// Executable was resolved on disk, but failed to answer `--version`.
    Unhealthy { path: PathBuf, error: String },
    /// Executable could not be resolved (not on `PATH`, missing, or not
    /// executable).
    Missing { error: String },
}

impl BinaryProbe {
    /// Resolved executable path when the binary is ready to run.
    pub fn ready_path(&self) -> Option<&Path> {
        match self {
            Self::Ready { path, .. } => Some(path),
            Self::Unhealthy { .. } | Self::Missing { .. } => None,
        }
    }

    /// Resolved executable path on disk, even if `--version` failed.
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::Ready { path, .. } | Self::Unhealthy { path, .. } => {
                Some(path)
            }
            Self::Missing { .. } => None,
        }
    }

    /// Reported CLI version string, present only when ready.
    pub fn version(&self) -> Option<&str> {
        match self {
            Self::Ready { version, .. } => version.as_deref(),
            Self::Unhealthy { .. } | Self::Missing { .. } => None,
        }
    }

    /// Probe error message, present whenever the binary is not ready.
    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Ready { .. } => None,
            Self::Unhealthy { error, .. } | Self::Missing { error } => {
                Some(error)
            }
        }
    }
}

/// Where the CLI providers look for a CLI by name: the directories the
/// host says, in `PATH`'s form, in place of the process's `PATH`. A host
/// gives it to every plugin (`Services::with`); a host that gives none
/// looks in `PATH`. A test's host gives [`CliSearchPath::nowhere`], so
/// what it offers does not hang on the CLIs of the machine it runs on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliSearchPath(pub OsString);

impl CliSearchPath {
    /// No directory: no CLI is found by name.
    pub fn nowhere() -> Self {
        Self(OsString::new())
    }
}

/// The executable `name` is, in `search`'s directories, or in `PATH`'s
/// without one.
fn find(name: &str, search: Option<&CliSearchPath>) -> Option<PathBuf> {
    match search {
        Some(CliSearchPath(dirs)) => {
            let cwd = std::env::current_dir().ok()?;
            which::which_in(name, Some(dirs), cwd).ok()
        }
        None => which::which(name).ok(),
    }
}

/// The file the configured path `custom` names, when it can be run. A
/// configured binary is a path, taken as it is: it is not looked for by
/// name, wherever CLIs are looked for.
fn configured(custom: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(custom);
    if !path.is_file() {
        return Err(format!("Configured binary `{custom}` was not found"));
    }
    if !executable(&path) {
        return Err(format!("Configured binary `{custom}` is not executable"));
    }
    Ok(path)
}

/// Whether anyone may run the file at `path`.
#[cfg(unix)]
fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .is_ok_and(|file| file.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn executable(_path: &Path) -> bool {
    true
}

/// Resolves a CLI executable, the path the person configured
/// (`custom_path`) in place of any lookup, else by name (in `search`'s
/// directories, else `PATH`'s), then runs `<bin> --version` with a short
/// timeout to confirm it executes.
pub async fn probe_binary(
    default_name: &str,
    custom_path: Option<&str>,
    search: Option<&CliSearchPath>,
) -> BinaryProbe {
    let resolved = match custom_path.map(str::trim).filter(|p| !p.is_empty()) {
        Some(custom) => configured(custom),
        None => find(default_name, search)
            .ok_or_else(|| format!("`{default_name}` was not found on PATH")),
    };

    let path = match resolved {
        Ok(path) => path,
        Err(error) => return BinaryProbe::Missing { error },
    };

    match read_stdout(&path, &["--version"], Duration::from_secs(5)).await {
        Ok(out) => {
            let version = out
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .map(str::to_owned);
            BinaryProbe::Ready { path, version }
        }
        Err(error) => BinaryProbe::Unhealthy { path, error },
    }
}

/// Runs a short-lived CLI command and returns its UTF-8 stdout.
pub async fn read_stdout(
    binary: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<String, String> {
    let mut cmd = Command::new(binary);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = tokio::time::timeout(timeout, cmd.output())
        .await
        .map_err(|_| {
            format!(
                "`{}` timed out after {}s",
                binary.display(),
                timeout.as_secs()
            )
        })?
        .map_err(|e| format!("failed to run `{}`: {e}", binary.display()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        return Err(if detail.is_empty() {
            format!(
                "`{}` exited with status {}",
                binary.display(),
                output.status
            )
        } else {
            format!("`{}` failed: {detail}", binary.display())
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Outcome of a streamed CLI execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamOutcome {
    pub exit_code: Option<i32>,
    pub stderr: String,
    pub cancelled: bool,
}

/// Live NDJSON-streaming subprocess handle.
///
/// Call [`Self::next_line`] in a loop while borrowing any local async state
/// freely, then call [`Self::finish`] to collect exit status and stderr.
pub struct NdjsonProcess {
    child: tokio::process::Child,
    lines: tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
    stderr_task: tokio::task::JoinHandle<String>,
    cancel: CancellationToken,
    cancelled: bool,
}

impl NdjsonProcess {
    /// Spawns `binary` with `args` in `working_dir`, optionally writing
    /// `stdin_text` and closing stdin immediately.
    pub fn spawn(
        binary: &Path,
        args: &[String],
        working_dir: Option<&Path>,
        stdin_text: Option<&str>,
        cancel: CancellationToken,
    ) -> Result<Self, String> {
        let mut cmd = Command::new(binary);
        cmd.args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(if stdin_text.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .kill_on_drop(true);
        if let Some(dir) = working_dir {
            cmd.current_dir(dir);
        }

        let mut child = cmd.spawn().map_err(|e| {
            format!("failed to spawn `{}`: {e}", binary.display())
        })?;

        if let Some(input) = stdin_text
            && let Some(mut stdin) = child.stdin.take()
        {
            let bytes = input.as_bytes().to_vec();
            tokio::spawn(async move {
                let _ = stdin.write_all(&bytes).await;
                let _ = stdin.shutdown().await;
            });
        }

        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "child stdout was not piped".to_owned())?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| "child stderr was not piped".to_owned())?;

        let stderr_task = tokio::spawn(async move {
            let mut reader = stderr.take(MAX_STDERR_BYTES as u64);
            let mut buf = Vec::new();
            let _ = reader.read_to_end(&mut buf).await;
            String::from_utf8_lossy(&buf).into_owned()
        });

        Ok(Self {
            child,
            lines: BufReader::new(stdout).lines(),
            stderr_task,
            cancel,
            cancelled: false,
        })
    }

    /// Reads the next non-empty trimmed line from stdout, or returns `None`
    /// on EOF or cancellation (killing the child on cancel).
    pub async fn next_line(&mut self) -> Option<String> {
        loop {
            tokio::select! {
                biased;
                _ = self.cancel.cancelled() => {
                    self.cancelled = true;
                    let _ = self.child.kill().await;
                    return None;
                }
                next = self.lines.next_line() => {
                    match next {
                        Ok(Some(line)) => {
                            let trimmed = line.trim();
                            if !trimmed.is_empty() {
                                return Some(trimmed.to_owned());
                            }
                        }
                        Ok(None) | Err(_) => return None,
                    }
                }
            }
        }
    }

    /// Waits for the subprocess to exit and returns its status and stderr.
    pub async fn finish(mut self) -> StreamOutcome {
        let status = self.child.wait().await.ok();
        let stderr = self.stderr_task.await.unwrap_or_default();
        StreamOutcome {
            exit_code: status.and_then(|s| s.code()),
            stderr,
            cancelled: self.cancelled,
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "#[tokio::test] expands to Runtime::block_on"
)]
mod tests {
    use super::*;

    /// A CLI named `name` in `dir` that answers `--version`.
    #[cfg(unix)]
    fn cli(dir: &Path, name: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, "#!/bin/sh\necho 1.2.3\n").unwrap();
        let mut permissions = std::fs::metadata(&path).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&path, permissions).unwrap();
        path
    }

    // The host tests failed on a machine with `claude` on `PATH`: the
    // provider found it and offered its models. A host that says where
    // CLIs are looked for is not answered from `PATH`.
    #[tokio::test]
    async fn a_cli_on_path_is_not_found_when_the_host_looks_nowhere() {
        assert!(which::which("sh").is_ok(), "`sh` is on PATH");
        let nowhere = CliSearchPath::nowhere();
        let probe = probe_binary("sh", None, Some(&nowhere)).await;
        assert_eq!(
            probe,
            BinaryProbe::Missing {
                error: "`sh` was not found on PATH".to_owned(),
            }
        );
    }

    // A configured binary was looked for by name when no file was at
    // its path, so a name on `PATH` stood in for a path that is not
    // there. It is a path, used in place of the lookup.
    #[tokio::test]
    async fn a_configured_binary_is_not_looked_for_by_name() {
        assert!(which::which("sh").is_ok(), "`sh` is on PATH");
        for search in [None, Some(CliSearchPath::nowhere())] {
            let probe =
                probe_binary("other", Some("sh"), search.as_ref()).await;
            assert_eq!(
                probe,
                BinaryProbe::Missing {
                    error: "Configured binary `sh` was not found".to_owned(),
                }
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_configured_file_that_cannot_be_run_is_said_so() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("heiko-test-cli");
        std::fs::write(&path, "#!/bin/sh\necho 1.2.3\n").unwrap();
        let probe = probe_binary("other", path.to_str(), None).await;
        assert_eq!(
            probe,
            BinaryProbe::Missing {
                error: format!(
                    "Configured binary `{}` is not executable",
                    path.display()
                ),
            }
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_cli_that_fails_version_check_is_unhealthy_with_its_path() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broken-cli");
        std::fs::write(&path, "#!/bin/sh\necho boom >&2\nexit 1\n").unwrap();
        let mut permissions = std::fs::metadata(&path).unwrap().permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&path, permissions).unwrap();

        let probe = probe_binary("other", path.to_str(), None).await;
        assert_eq!(
            probe,
            BinaryProbe::Unhealthy {
                path: path.clone(),
                error: format!("`{}` failed: boom", path.display()),
            }
        );
        assert_eq!(probe.ready_path(), None);
        assert_eq!(probe.path(), Some(path.as_path()));
        assert_eq!(probe.version(), None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_cli_is_found_in_the_directories_the_host_says() {
        let dir = tempfile::tempdir().unwrap();
        let path = cli(dir.path(), "heiko-test-cli");
        assert!(which::which("heiko-test-cli").is_err(), "not on PATH");
        let search = CliSearchPath(dir.path().as_os_str().to_owned());
        let probe = probe_binary("heiko-test-cli", None, Some(&search)).await;
        assert_eq!(
            probe,
            BinaryProbe::Ready {
                path: path.clone(),
                version: Some("1.2.3".to_owned()),
            }
        );
        // Without a host's word the process's `PATH` is searched.
        let probe = probe_binary("heiko-test-cli", None, None).await;
        assert!(matches!(probe, BinaryProbe::Missing { .. }));
        // A configured file is taken as it is, wherever CLIs are looked for.
        let nowhere = CliSearchPath::nowhere();
        let probe = probe_binary("other", path.to_str(), Some(&nowhere)).await;
        assert_eq!(probe.ready_path(), Some(path.as_path()));
    }

    #[tokio::test]
    async fn streams_ndjson_lines_and_captures_stdin() {
        let cancel = CancellationToken::new();
        let mut proc = NdjsonProcess::spawn(
            Path::new("sh"),
            &[
                "-c".to_owned(),
                "cat; printf '\\n{\"done\":true}\\n'".to_owned(),
            ],
            None,
            Some("{\"hello\":\"world\"}"),
            cancel,
        )
        .expect("sh spawns");
        let mut seen = Vec::new();
        while let Some(line) = proc.next_line().await {
            seen.push(line);
        }
        let outcome = proc.finish().await;
        assert!(!outcome.cancelled);
        assert_eq!(outcome.exit_code, Some(0));
        assert_eq!(seen, vec!["{\"hello\":\"world\"}", "{\"done\":true}"]);
    }

    #[tokio::test]
    async fn cancels_long_running_subprocess_cleanly() {
        let cancel = CancellationToken::new();
        let trigger = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            trigger.cancel();
        });
        let mut proc = NdjsonProcess::spawn(
            Path::new("sh"),
            &["-c".to_owned(), "sleep 30".to_owned()],
            None,
            None,
            cancel,
        )
        .expect("sh spawns");
        while proc.next_line().await.is_some() {}
        let outcome = proc.finish().await;
        assert!(outcome.cancelled);
    }
}

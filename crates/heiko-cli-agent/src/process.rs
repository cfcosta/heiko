//! Subprocess detection, probing, and cancel-safe NDJSON line streaming.

use std::{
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
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BinaryProbe {
    pub path: Option<PathBuf>,
    pub version: Option<String>,
    pub error: Option<String>,
}

/// Resolves a CLI executable from an optional user override or `PATH`,
/// then runs `<bin> --version` with a short timeout to confirm it executes.
pub async fn probe_binary(
    default_name: &str,
    custom_path: Option<&str>,
) -> BinaryProbe {
    let resolved = match custom_path.map(str::trim).filter(|p| !p.is_empty()) {
        Some(custom) => {
            let path = PathBuf::from(custom);
            if path.is_file() {
                Ok(path)
            } else {
                which::which(custom).map_err(|_| {
                    format!("Configured binary `{custom}` was not found")
                })
            }
        }
        None => which::which(default_name)
            .map_err(|_| format!("`{default_name}` was not found on PATH")),
    };

    let path = match resolved {
        Ok(path) => path,
        Err(error) => {
            return BinaryProbe {
                path: None,
                version: None,
                error: Some(error),
            };
        }
    };

    match read_stdout(&path, &["--version"], Duration::from_secs(5)).await {
        Ok(out) => {
            let version = out
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .map(str::to_owned);
            BinaryProbe {
                path: Some(path),
                version,
                error: None,
            }
        }
        Err(err) => BinaryProbe {
            path: Some(path),
            version: None,
            error: Some(err),
        },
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

/// Spawns `binary` with `args` in `working_dir`, optionally writes `stdin_text`
/// and closes stdin, then streams stdout line-by-line to `on_line` while
/// capturing stderr and honoring `cancel`.
pub async fn run_ndjson_stream<F, Fut>(
    binary: &Path,
    args: &[String],
    working_dir: Option<&Path>,
    stdin_text: Option<&str>,
    cancel: &CancellationToken,
    mut on_line: F,
) -> Result<StreamOutcome, String>
where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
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

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn `{}`: {e}", binary.display()))?;

    if let Some(input) = stdin_text {
        if let Some(mut stdin) = child.stdin.take() {
            let bytes = input.as_bytes().to_vec();
            tokio::spawn(async move {
                let _ = stdin.write_all(&bytes).await;
                let _ = stdin.shutdown().await;
            });
        }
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

    let mut lines = BufReader::new(stdout).lines();
    let mut cancelled = false;
    loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                cancelled = true;
                let _ = child.kill().await;
                break;
            }
            next = lines.next_line() => {
                match next {
                    Ok(Some(line)) => {
                        let trimmed = line.trim();
                        if !trimmed.is_empty() {
                            on_line(trimmed.to_owned()).await;
                        }
                    }
                    Ok(None) => break,
                    Err(_) => break,
                }
            }
        }
    }

    let status = child.wait().await.ok();
    let stderr_text = stderr_task.await.unwrap_or_default();

    Ok(StreamOutcome {
        exit_code: status.and_then(|s| s.code()),
        stderr: stderr_text,
        cancelled,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn streams_ndjson_lines_and_captures_stdin() {
        let cancel = CancellationToken::new();
        let mut seen = Vec::new();
        let outcome = run_ndjson_stream(
            Path::new("sh"),
            &[
                "-c".to_owned(),
                "cat; printf '\\n{\"done\":true}\\n'".to_owned(),
            ],
            None,
            Some("{\"hello\":\"world\"}"),
            &cancel,
            |line| {
                seen.push(line);
                async {}
            },
        )
        .await
        .expect("sh runs");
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
        let outcome = run_ndjson_stream(
            Path::new("sh"),
            &["-c".to_owned(), "sleep 30".to_owned()],
            None,
            None,
            &cancel,
            |_| async {},
        )
        .await
        .expect("sh spawns");
        assert!(outcome.cancelled);
    }
}

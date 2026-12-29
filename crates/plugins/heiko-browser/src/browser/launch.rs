//! A managed Chromium process owns a temporary profile until shutdown.

use std::{process::Stdio, time::Duration};

use anyhow::{Context, anyhow, bail};
use tempfile::TempDir;
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
};
use url::Url;

use crate::browser::discover::find_browser_binary;

const DEVTOOLS_PREFIX: &str = "DevTools listening on ";
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(15);
/// Parses a `DevTools listening on ws://...` line from Chromium's stderr.
fn parse_devtools_ws_url(line: &str) -> Option<Url> {
    let idx = line.find(DEVTOOLS_PREFIX)?;
    let rest = line[idx + DEVTOOLS_PREFIX.len()..].trim();
    let candidate = rest.split_whitespace().next()?;
    let parsed = Url::parse(candidate).ok()?;
    let local = match parsed.host()? {
        url::Host::Ipv4(addr) => addr.is_loopback(),
        url::Host::Ipv6(addr) => addr.is_loopback(),
        url::Host::Domain(name) => name == "localhost",
    };
    (local
        && parsed.scheme() == "ws"
        && parsed.port().is_some()
        && parsed
            .path()
            .strip_prefix("/devtools/browser/")
            .is_some_and(|id| !id.is_empty()))
    .then_some(parsed)
}

/// A managed headless Chromium child process.
///
/// Field declaration order matters: `child` is declared before `_temp_user_data_dir`
/// so that on drop the child process is signaled before the temporary profile
/// directory is removed.
#[derive(Debug)]
pub(super) struct LaunchedBrowser {
    child: Child,
    ws_url: Url,
    _temp_user_data_dir: TempDir,
}

impl LaunchedBrowser {
    /// Spawns headless Chromium with an ephemeral remote-debugging port and waits
    /// for its DevTools WebSocket URL on stderr.
    pub(super) async fn spawn(binary: Option<&str>) -> anyhow::Result<Self> {
        let binary = find_browser_binary(binary)?;
        let temp_dir = tempfile::Builder::new()
            .prefix("heiko-browser-")
            .tempdir()
            .context("creating temporary Chromium user data directory")?;

        let mut user_data_arg = std::ffi::OsString::from("--user-data-dir=");
        user_data_arg.push(temp_dir.path());

        let mut cmd = Command::new(&binary);
        cmd.args([
            "--headless=new",
            "--remote-debugging-port=0",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-gpu",
            "--disable-dev-shm-usage",
        ])
        .arg(user_data_arg)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

        let mut child = cmd.spawn().with_context(|| {
            format!("spawning Chromium binary {}", binary.display())
        })?;

        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| anyhow!("failed to capture Chromium stderr"))?;

        let mut reader = BufReader::new(stderr);
        let mut recent_stderr: Vec<String> = Vec::new();

        let ws_result = tokio::time::timeout(LAUNCH_TIMEOUT, async {
            let mut line = String::new();
            loop {
                line.clear();
                let n = reader
                    .read_line(&mut line)
                    .await
                    .context("reading Chromium stderr")?;
                if n == 0 {
                    bail!(
                        "Chromium exited before printing DevTools URL (stderr: {})",
                        recent_stderr.join(" | ")
                    );
                }
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    if recent_stderr.len() >= 10 {
                        recent_stderr.remove(0);
                    }
                    recent_stderr.push(trimmed.to_string());
                }
                if let Some(ws_url) = parse_devtools_ws_url(trimmed) {
                    return Ok(ws_url);
                }
            }
        })
        .await;

        let ws_url = match ws_result {
            Ok(Ok(url)) => url,
            Ok(Err(err)) => {
                let _ = terminate_child(&mut child).await;
                return Err(err);
            }
            Err(_) => {
                let _ = terminate_child(&mut child).await;
                bail!(
                    "timed out after {}s waiting for Chromium DevTools URL (stderr: {})",
                    LAUNCH_TIMEOUT.as_secs(),
                    recent_stderr.join(" | ")
                );
            }
        };

        // Keep draining stderr in the background so Chromium never blocks on a full pipe.
        tokio::spawn(async move {
            let mut sink = tokio::io::sink();
            let _ = tokio::io::copy(&mut reader, &mut sink).await;
        });

        Ok(Self {
            child,
            ws_url,
            _temp_user_data_dir: temp_dir,
        })
    }

    /// Returns the `ws://...` DevTools debugger URL reported by Chromium.
    pub(super) fn ws_url(&self) -> &Url {
        &self.ws_url
    }

    /// Kills and reaps the Chromium child process cleanly.
    pub(super) async fn close(mut self) -> anyhow::Result<()> {
        terminate_child(&mut self.child).await
    }
}

async fn terminate_child(child: &mut Child) -> anyhow::Result<()> {
    if child.try_wait()?.is_some() {
        return Ok(());
    }
    let _ = child.start_kill();
    let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_devtools_ws_url_valid_ipv4() {
        let line = "DevTools listening on ws://127.0.0.1:9222/devtools/browser/abc-123";
        assert_eq!(
            parse_devtools_ws_url(line),
            Some(
                Url::parse("ws://127.0.0.1:9222/devtools/browser/abc-123")
                    .unwrap()
            )
        );
    }

    #[test]
    fn parse_devtools_ws_url_valid_ipv6() {
        let line = "DevTools listening on ws://[::1]:41234/devtools/browser/dead-beef\r\n";
        assert_eq!(
            parse_devtools_ws_url(line),
            Some(
                Url::parse("ws://[::1]:41234/devtools/browser/dead-beef")
                    .unwrap()
            )
        );
    }

    #[test]
    fn refuses_external_and_unscoped_endpoints() {
        for line in [
            "DevTools listening on ws://example.com:9222/devtools/browser/abc",
            "DevTools listening on ws://127.0.0.1/devtools/browser/abc",
            "DevTools listening on ws://127.0.0.1:9222/",
            "DevTools listening on ws://127.0.0.1:9222/devtools/browser/",
        ] {
            assert!(parse_devtools_ws_url(line).is_none());
        }
    }

    #[test]
    fn parse_devtools_ws_url_invalid_lines() {
        assert_eq!(parse_devtools_ws_url(""), None);
        assert_eq!(
            parse_devtools_ws_url("Some unrelated chromium warning"),
            None
        );
        assert_eq!(parse_devtools_ws_url("DevTools listening on "), None);
        assert_eq!(
            parse_devtools_ws_url("DevTools listening on not-a-url"),
            None
        );
        assert_eq!(
            parse_devtools_ws_url(
                "DevTools listening on http://127.0.0.1:9222/json/version"
            ),
            None
        );
    }
}

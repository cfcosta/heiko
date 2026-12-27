//! Headless Chromium spawning, stderr DevTools URL discovery, and port attachment.

use std::{path::PathBuf, process::Stdio, time::Duration};

use anyhow::{Context, anyhow, bail};
use serde::Deserialize;
use tempfile::TempDir;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    process::{Child, Command},
};
use url::Url;

use crate::browser::discover::find_browser_binary;

const DEVTOOLS_PREFIX: &str = "DevTools listening on ";
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(15);
const VERSION_ENDPOINT_TIMEOUT: Duration = Duration::from_secs(5);

/// Configuration for launching or attaching to a Chromium browser instance.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchConfig {
    /// Optional explicit path or executable name for the browser binary.
    pub binary: Option<String>,
    /// Optional local CDP debugging port to attach to instead of spawning.
    pub debug_port: Option<u16>,
    /// Optional user data directory for a spawned headless browser.
    /// When `None`, a temporary directory is created and removed on drop.
    pub user_data_dir: Option<PathBuf>,
}

/// Parses a `DevTools listening on ws://...` line from Chromium's stderr.
pub fn parse_devtools_ws_url(line: &str) -> Option<String> {
    let idx = line.find(DEVTOOLS_PREFIX)?;
    let rest = line[idx + DEVTOOLS_PREFIX.len()..].trim();
    let candidate = rest.split_whitespace().next()?;
    let parsed = Url::parse(candidate).ok()?;
    if !matches!(parsed.scheme(), "ws" | "wss") {
        return None;
    }
    parsed.host()?;
    Some(candidate.to_string())
}

#[derive(Debug, Deserialize)]
struct JsonVersionResponse {
    #[serde(rename = "webSocketDebuggerUrl")]
    web_socket_debugger_url: Option<String>,
}

/// Queries `http://127.0.0.1:<port>/json/version` over loopback HTTP/1.1 to
/// discover the browser's CDP WebSocket debugger URL.
///
/// Uses direct `TcpStream` HTTP/1.1 rather than `reqwest::Client` because the
/// workspace `reqwest` is built with `rustls-no-provider` and panics without a
/// preconfigured TLS provider even for plain `http://127.0.0.1` requests.
pub async fn fetch_ws_url_from_port(port: u16) -> anyhow::Result<String> {
    let endpoint = format!("http://127.0.0.1:{port}/json/version");

    let raw = tokio::time::timeout(VERSION_ENDPOINT_TIMEOUT, async {
        let mut stream =
            TcpStream::connect(("127.0.0.1", port)).await.with_context(|| {
                format!("connecting to Chromium DevTools endpoint {endpoint}")
            })?;

        let request = format!(
            "GET /json/version HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
        );
        stream
            .write_all(request.as_bytes())
            .await
            .with_context(|| format!("sending HTTP request to {endpoint}"))?;

        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await.with_context(|| {
            format!("reading HTTP response from {endpoint}")
        })?;
        Ok::<Vec<u8>, anyhow::Error>(buf)
    })
    .await
    .map_err(|_| {
        anyhow!(
            "timed out after {}s querying {endpoint}",
            VERSION_ENDPOINT_TIMEOUT.as_secs()
        )
    })??;

    let response = String::from_utf8(raw)
        .with_context(|| format!("non-UTF-8 HTTP response from {endpoint}"))?;

    let (headers, body) = response
        .split_once("\r\n\r\n")
        .or_else(|| response.split_once("\n\n"))
        .ok_or_else(|| anyhow!("malformed HTTP response from {endpoint}"))?;

    let status_line = headers.lines().next().unwrap_or_default();
    let status_code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| {
            anyhow!("malformed HTTP status line from {endpoint}: {status_line}")
        })?;
    if !(200..300).contains(&status_code) {
        bail!(
            "Chromium DevTools endpoint {endpoint} returned HTTP {status_code}"
        );
    }

    let is_chunked = headers.lines().any(|line| {
        line.split_once(':').is_some_and(|(k, v)| {
            k.eq_ignore_ascii_case("transfer-encoding")
                && v.to_ascii_lowercase().contains("chunked")
        })
    });
    let json_body = if is_chunked {
        decode_chunked_body(body).with_context(|| {
            format!("decoding chunked HTTP body from {endpoint}")
        })?
    } else {
        body.to_string()
    };

    let parsed_body: JsonVersionResponse = serde_json::from_str(&json_body)
        .with_context(|| format!("parsing JSON from {endpoint}"))?;

    let ws_url = parsed_body
        .web_socket_debugger_url
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            anyhow!("{endpoint} response missing webSocketDebuggerUrl")
        })?;

    let parsed = Url::parse(&ws_url).with_context(|| {
        format!("invalid webSocketDebuggerUrl from {endpoint}: {ws_url}")
    })?;
    if !matches!(parsed.scheme(), "ws" | "wss") {
        bail!(
            "unexpected webSocketDebuggerUrl scheme from {endpoint}: {ws_url}"
        );
    }

    Ok(ws_url)
}

fn decode_chunked_body(mut input: &str) -> anyhow::Result<String> {
    let mut out = String::new();
    loop {
        let Some((size_line, rest)) = input.split_once("\r\n") else {
            bail!("unexpected end of chunked body");
        };
        let size_hex = size_line.split(';').next().unwrap_or_default().trim();
        let size = usize::from_str_radix(size_hex, 16)
            .with_context(|| format!("invalid chunk size: {size_hex}"))?;
        if size == 0 {
            break;
        }
        if rest.len() < size {
            bail!("truncated chunked body");
        }
        out.push_str(&rest[..size]);
        input = rest[size..].strip_prefix("\r\n").unwrap_or(&rest[size..]);
    }
    Ok(out)
}

/// A managed headless Chromium child process.
///
/// Field declaration order matters: `child` is declared before `_temp_user_data_dir`
/// so that on drop the child process is signaled before the temporary profile
/// directory is removed.
#[derive(Debug)]
pub struct LaunchedBrowser {
    child: Option<Child>,
    ws_url: String,
    port: u16,
    _temp_user_data_dir: Option<TempDir>,
}

impl LaunchedBrowser {
    /// Spawns headless Chromium with an ephemeral remote-debugging port and waits
    /// for its DevTools WebSocket URL on stderr.
    pub async fn spawn(cfg: &LaunchConfig) -> anyhow::Result<Self> {
        let binary = find_browser_binary(cfg.binary.as_deref())?;

        let (user_data_dir, temp_dir) = match &cfg.user_data_dir {
            Some(dir) => (dir.clone(), None),
            None => {
                let tmp = tempfile::Builder::new()
                    .prefix("heiko-browser-")
                    .tempdir()
                    .context(
                        "creating temporary Chromium user data directory",
                    )?;
                (tmp.path().to_path_buf(), Some(tmp))
            }
        };

        let mut user_data_arg = std::ffi::OsString::from("--user-data-dir=");
        user_data_arg.push(&user_data_dir);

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

        let parsed = Url::parse(&ws_url).with_context(|| {
            format!("parsing Chromium DevTools URL: {ws_url}")
        })?;
        let port = parsed.port().ok_or_else(|| {
            anyhow!("Chromium DevTools URL missing port: {ws_url}")
        })?;

        // Keep draining stderr in the background so Chromium never blocks on a full pipe.
        tokio::spawn(async move {
            let mut sink = tokio::io::sink();
            let _ = tokio::io::copy(&mut reader, &mut sink).await;
        });

        Ok(Self {
            child: Some(child),
            ws_url,
            port,
            _temp_user_data_dir: temp_dir,
        })
    }

    /// Returns the `ws://...` DevTools debugger URL reported by Chromium.
    pub fn ws_url(&self) -> &str {
        &self.ws_url
    }

    /// Returns the TCP port Chromium is listening on.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Kills and reaps the Chromium child process cleanly.
    pub async fn close(&mut self) -> anyhow::Result<()> {
        if let Some(mut child) = self.child.take() {
            terminate_child(&mut child).await?;
        }
        self._temp_user_data_dir = None;
        Ok(())
    }
}

impl Drop for LaunchedBrowser {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
            let _ = child.try_wait();
        }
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
#[allow(clippy::disallowed_methods)]
mod tests {
    use super::*;

    #[test]
    fn parse_devtools_ws_url_valid_ipv4() {
        let line = "DevTools listening on ws://127.0.0.1:9222/devtools/browser/abc-123";
        assert_eq!(
            parse_devtools_ws_url(line),
            Some("ws://127.0.0.1:9222/devtools/browser/abc-123".to_string())
        );
    }

    #[test]
    fn parse_devtools_ws_url_valid_ipv6() {
        let line = "DevTools listening on ws://[::1]:41234/devtools/browser/dead-beef\r\n";
        assert_eq!(
            parse_devtools_ws_url(line),
            Some("ws://[::1]:41234/devtools/browser/dead-beef".to_string())
        );
    }

    #[test]
    fn parse_devtools_ws_url_with_leading_log_prefix_and_wss() {
        let line = "[0101/120000.123:INFO] DevTools listening on wss://localhost:9443/devtools/browser/uuid-1";
        assert_eq!(
            parse_devtools_ws_url(line),
            Some("wss://localhost:9443/devtools/browser/uuid-1".to_string())
        );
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

    #[tokio::test]
    async fn fetch_ws_url_from_port_reads_json_version() {
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind loopback http listener");
        let port = listener.local_addr().expect("local addr").port();
        let expected_ws =
            format!("ws://127.0.0.1:{port}/devtools/browser/test-id");
        let body = format!(
            r#"{{"Browser":"Fake/1.0","webSocketDebuggerUrl":"{expected_ws}"}}"#
        );

        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept http");
            let mut req_buf = [0u8; 1024];
            let n = stream.read(&mut req_buf).await.expect("read request");
            let req = String::from_utf8_lossy(&req_buf[..n]);
            assert!(req.starts_with("GET /json/version "));

            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(resp.as_bytes()).await.expect("write resp");
        });

        let got = fetch_ws_url_from_port(port)
            .await
            .expect("fetch_ws_url_from_port");
        assert_eq!(got, expected_ws);
        server.await.expect("server exited cleanly");
    }
}

//! End-to-end HTTP tests for `heiko_net::github::GithubTransport` against
//! local TCP listeners: token injection, scrubbing, ETag `304` caching with
//! live rate-limit headers, `429` rate-limit blocking, and single-hop
//! auth-stripped redirects for Actions job logs.

#![allow(
    clippy::disallowed_methods,
    reason = "tokio::test is a synchronous test entry point (ADR 0028)"
)]

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use heiko_net::{
    github::{GithubError, GithubRequest, GithubTransport, LogRequest},
    secrets::SecretStore,
};
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use tokio_util::sync::CancellationToken;

async fn read_http_request(stream: &mut tokio::net::TcpStream) -> String {
    let mut buf = vec![0u8; 8192];
    let n = stream.read(&mut buf).await.unwrap_or(0);
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

async fn spawn_server<F>(handler: F) -> String
where
    F: Fn(String) -> String + Send + Sync + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handler = Arc::new(handler);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let handler = handler.clone();
            tokio::spawn(async move {
                let req = read_http_request(&mut stream).await;
                let resp = handler(req);
                let _ = stream.write_all(resp.as_bytes()).await;
            });
        }
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn request_injects_token_scrubs_echo_and_caches_etag_304() {
    let token = "gho_super_secret_token_987654321";
    let dir = tempfile::tempdir().unwrap();
    let store = SecretStore::in_dir(dir.path());
    store.set("github", token).await.unwrap();

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = hits.clone();
    let token_str = token.to_owned();

    let base = spawn_server(move |raw| {
        let lower = raw.to_ascii_lowercase();
        assert!(
            lower.contains(&format!("authorization: bearer {token_str}")),
            "expected bearer token in request: {raw}"
        );
        assert!(
            lower.contains("x-github-api-version: 2022-11-28"),
            "expected pinned api version header: {raw}"
        );
        let n = hits_clone.fetch_add(1, Ordering::SeqCst);
        if n == 0 {
            let body = format!(r#"{{"login":"octocat","leak":"{token_str}"}}"#);
            format!(
                "HTTP/1.1 200 OK\r\n\
                 Content-Type: application/json\r\n\
                 ETag: \"v1\"\r\n\
                 X-RateLimit-Remaining: 4999\r\n\
                 X-RateLimit-Reset: 1899999999\r\n\
                 Content-Length: {}\r\n\r\n{body}",
                body.len()
            )
        } else {
            assert!(
                lower.contains("if-none-match: \"v1\""),
                "second request must send If-None-Match: {raw}"
            );
            "HTTP/1.1 304 Not Modified\r\n\
             ETag: \"v1\"\r\n\
             X-RateLimit-Remaining: 4800\r\n\
             X-RateLimit-Reset: 1899999999\r\n\
             Content-Length: 0\r\n\r\n"
                .to_owned()
        }
    })
    .await;

    let transport = GithubTransport::with_base(base, Some(store));
    let req = GithubRequest::parse(&json!({ "path": "/user" })).unwrap();

    let first = transport
        .request("plugin-a", &req, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(first.status, 200);
    assert!(!first.cached);
    assert!(
        !first.body.contains(token),
        "token must be scrubbed from body"
    );
    assert_eq!(first.json["login"], "octocat");
    assert_eq!(first.rate_limit.remaining, Some(4999));

    let second = transport
        .request("plugin-a", &req, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(second.status, 200);
    assert!(second.cached);
    assert_eq!(second.json["login"], "octocat");
    assert_eq!(
        second.rate_limit.remaining,
        Some(4800),
        "304 must return live rate-limit headers, not cached ones"
    );
    assert_eq!(hits.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn request_fails_with_not_signed_in_when_token_missing() {
    let dir = tempfile::tempdir().unwrap();
    let store = SecretStore::in_dir(dir.path());
    let transport =
        GithubTransport::with_base("http://127.0.0.1:9", Some(store));
    let req = GithubRequest::parse(&json!({ "path": "/user" })).unwrap();
    let err = transport
        .request("p", &req, &CancellationToken::new())
        .await
        .unwrap_err();
    assert_eq!(err, GithubError::NotSignedIn);
}

#[tokio::test]
async fn rate_limit_429_blocks_subsequent_calls_without_hitting_server() {
    let dir = tempfile::tempdir().unwrap();
    let store = SecretStore::in_dir(dir.path());
    store
        .set("github", "gho_rate_limit_test_12345")
        .await
        .unwrap();

    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = hits.clone();
    let base = spawn_server(move |_raw| {
        hits_clone.fetch_add(1, Ordering::SeqCst);
        "HTTP/1.1 429 Too Many Requests\r\n\
         Retry-After: 60\r\n\
         Content-Length: 0\r\n\r\n"
            .to_owned()
    })
    .await;

    let transport = GithubTransport::with_base(base, Some(store));
    let req =
        GithubRequest::parse(&json!({ "path": "/repos/acme/api/issues" }))
            .unwrap();

    let err1 = transport
        .request("p", &req, &CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(err1, GithubError::RateLimited { .. }));
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // Second call is rejected locally without touching the server.
    let err2 = transport
        .request("p", &req, &CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(err2, GithubError::RateLimited { .. }));
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn download_log_strips_auth_on_redirect_and_tails_lines() {
    let token = "gho_log_secret_token_55555";
    let dir = tempfile::tempdir().unwrap();
    let store = SecretStore::in_dir(dir.path());
    store.set("github", token).await.unwrap();

    let token_for_blob = token.to_owned();
    let blob_base = spawn_server(move |raw| {
        let lower = raw.to_ascii_lowercase();
        assert!(
            !lower.contains("authorization:"),
            "Authorization header must NEVER be forwarded to redirected log host: {raw}"
        );
        let body = format!(
            "line 1\nline 2\nline 3 secret={token_for_blob}\nline 4 failed test\n"
        );
        format!(
            "HTTP/1.1 200 OK\r\n\
             Content-Type: text/plain\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
    })
    .await;

    let redirect_target = format!("{blob_base}/signed-log.txt?sig=abc");
    let token_for_api = token.to_owned();
    let api_base = spawn_server(move |raw| {
        let lower = raw.to_ascii_lowercase();
        assert!(
            lower.contains(&format!("authorization: bearer {token_for_api}")),
            "initial API call must carry bearer token: {raw}"
        );
        format!(
            "HTTP/1.1 302 Found\r\n\
             Location: {redirect_target}\r\n\
             Content-Length: 0\r\n\r\n"
        )
    })
    .await;

    let transport = GithubTransport::with_base(api_base, Some(store));
    let req = LogRequest::parse(&json!({
        "repo": "acme/api",
        "job_id": 42,
        "tail_lines": 2,
    }))
    .unwrap();

    let reply = transport
        .download_log(&req, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(reply.total_lines, 4);
    assert!(reply.truncated);
    assert!(
        !reply.text.contains(token),
        "token must be scrubbed from log tail"
    );
    assert!(reply.text.contains("line 3 secret="));
    assert!(reply.text.ends_with("line 4 failed test"));
}

//! Host boundary tests for `uses.github` (ADR 0095):
//! - A plugin declaring `uses.github = true` reaches GitHub with the forge's
//!   token without ever seeing the secret.
//! - A plugin without `uses.github` is denied `cmd.github.request`.
//! - A plugin declaring both `uses.github = true` and `api.github.com` in
//!   `uses.network` is rejected at load time.

use std::sync::Arc;

use heiko_luau_plugins::runtime::{Context, Files, Hook, NoReach, load};
use heiko_net::{github::GithubTransport, secrets::SecretStore};
use heiko_testing::block_on_io;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use tokio_util::sync::CancellationToken;

fn make_plugin(name: &str, source: &str) -> Files {
    let mut files = Files::named(name);
    files.source = source.to_owned();
    files
}

#[test]
fn uses_github_injects_forge_token_without_exposing_secret() {
    let token = "gho_host_boundary_token_12345";
    let dir = tempfile::tempdir().unwrap();
    let secrets_path = dir.path().join("heiko-github.json");
    block_on_io(SecretStore::new(&secrets_path).set("github", token)).unwrap();

    let (base, _guard) = block_on_io(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let expected_auth = format!("authorization: bearer {token}");
        let handle = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let expected = expected_auth.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let raw =
                        String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                    let status = if raw.contains(&expected) {
                        "200 OK"
                    } else {
                        "401 Unauthorized"
                    };
                    let body =
                        format!(r#"{{"login":"octocat","echo":"{token}"}}"#);
                    let resp = format!(
                        "HTTP/1.1 {status}\r\n\
                         Content-Type: application/json\r\n\
                         Content-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                });
            }
        });
        (format!("http://{addr}"), handle)
    });

    let source = r#"
local heiko = require("heiko")
return heiko.plugin({
    uses = { github = true },
    actions = {
        whoami = function()
            return heiko.await(heiko.cmd.github.request({ path = "/user" }))
        end,
    },
})
"#;
    let loaded =
        block_on_io(load("gh-reader", make_plugin("gh-reader", source)))
            .unwrap();
    let transport =
        GithubTransport::with_base(base, Some(SecretStore::new(&secrets_path)));
    let context = Context {
        now: json!({ "unix": 1_794_302_400 }),
        github: Some(transport),
        ..Default::default()
    };

    let output = block_on_io(loaded.call(
        &Hook::Action("whoami".into()),
        Value::Null,
        &context,
        Arc::new(NoReach),
        CancellationToken::new(),
    ))
    .unwrap();

    assert_eq!(output.value["status"], 200);
    assert_eq!(output.value["json"]["login"], "octocat");
    assert!(
        !output.value.to_string().contains(token),
        "forge token must never be visible to plugin Luau"
    );
}

#[test]
fn plugin_without_uses_github_is_denied() {
    let source = r#"
local heiko = require("heiko")
return heiko.plugin({
    actions = {
        whoami = function()
            return heiko.await(heiko.cmd.github.request({ path = "/user" }))
        end,
    },
})
"#;
    let loaded =
        block_on_io(load("no-gh", make_plugin("no-gh", source))).unwrap();
    let context = Context {
        now: json!({ "unix": 1_794_302_400 }),
        github: Some(GithubTransport::with_base("http://127.0.0.1:9", None)),
        ..Default::default()
    };

    let err = block_on_io(loaded.call(
        &Hook::Action("whoami".into()),
        Value::Null,
        &context,
        Arc::new(NoReach),
        CancellationToken::new(),
    ))
    .unwrap_err();
    assert!(
        err.contains("uses.github"),
        "expected uses.github denial, got: {err}"
    );
}

#[test]
fn uses_github_rejects_api_github_com_in_uses_network() {
    let source = r#"
local heiko = require("heiko")
return heiko.plugin({
    uses = {
        github = true,
        network = { "api.github.com" },
    },
})
"#;
    let err =
        block_on_io(load("dup-gh", make_plugin("dup-gh", source))).unwrap_err();
    assert!(
        err.contains("api.github.com"),
        "expected duplicate api.github.com rejection, got: {err}"
    );
}

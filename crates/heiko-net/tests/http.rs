//! Hegel property tests for `heiko_net::http::Request`: parsing validation
//! and the HTTPS-only secret guard across loopback and non-loopback hosts.

use std::collections::BTreeMap;

use hegel::{TestCase, generators as gs};
use heiko_net::http::{MAX_TIMEOUT, Request};
use serde_json::{Value, json};

/// Property: `Request::parse` accepts valid HTTP(S) requests with allowed
/// methods and positive bounded timeouts, and rejects non-HTTP(S) schemes,
/// unknown methods, unknown fields, and out-of-range timeouts.
#[hegel::test(test_cases = 200)]
fn request_parse_enforces_scheme_method_timeout_and_fields(tc: TestCase) {
    let scheme = tc.draw(gs::sampled_from(vec![
        "http",
        "https",
        "ftp",
        "file",
        "ws",
        "wss",
        "javascript",
        "data",
    ]));
    let method = tc.draw(gs::sampled_from(vec![
        "GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "get", "post",
        "TRACE", "CONNECT", "BREW", "",
    ]));
    let host = tc.draw(gs::sampled_from(vec![
        "example.com",
        "localhost",
        "127.0.0.1",
        "[::1]",
    ]));
    let timeout_kind = tc.draw(gs::integers::<u8>().min_value(0).max_value(5));
    let timeout: Value = match timeout_kind {
        0 => Value::Null,
        1 => json!(
            tc.draw(
                gs::floats::<f64>()
                    .min_value(0.01)
                    .max_value(MAX_TIMEOUT.as_secs_f64())
            )
        ),
        2 => json!(0.0),
        3 => json!(-1.5),
        4 => json!(MAX_TIMEOUT.as_secs_f64() + 1.0),
        _ => json!("10"),
    };
    let extra_field = tc.draw(gs::booleans());

    let url = format!("{scheme}://{host}/v1/items");
    let mut spec = json!({
        "method": method,
        "url": url,
        "timeout": timeout,
    });
    if extra_field {
        spec.as_object_mut()
            .unwrap()
            .insert("unknown_key".into(), json!(true));
    }

    let parsed = Request::parse(&spec);
    let scheme_ok = matches!(scheme, "http" | "https");
    let method_ok = matches!(
        method.to_ascii_uppercase().as_str(),
        "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD"
    );
    let timeout_ok = matches!(timeout_kind, 0 | 1);
    let should_ok = scheme_ok && method_ok && timeout_ok && !extra_field;

    assert_eq!(
        parsed.is_ok(),
        should_ok,
        "spec={spec:?}, result={parsed:?}"
    );
}

/// Property: `Request::ready` allows secrets over `https://` for any host and
/// over `http://` ONLY for exact loopback hosts (`localhost`, `127.0.0.0/8`,
/// `[::1]`). Plaintext `http://` with secrets to any non-loopback IPv4, IPv6,
/// IPv4-mapped IPv6 (`[::ffff:127.0.0.1]`), or hostname (including lookalikes
/// like `localhost.evil.com`) is always refused, whether the secret is in a
/// header or nested deep inside a JSON body.
#[hegel::test(test_cases = 300)]
fn request_ready_blocks_secrets_over_non_loopback_plaintext_http(tc: TestCase) {
    let scheme = tc.draw(gs::sampled_from(vec!["http", "https"]));
    let host_class = tc.draw(gs::integers::<u8>().min_value(0).max_value(9));
    let (host, is_loopback) = match host_class {
        0 => {
            // Case variations of `localhost`.
            let h = tc.draw(gs::sampled_from(vec![
                "localhost",
                "LOCALHOST",
                "LocalHost",
            ]));
            (h.to_owned(), true)
        }
        1 => {
            // Any IPv4 in 127.0.0.0/8 is loopback.
            let b = tc.draw(gs::integers::<u8>());
            let c = tc.draw(gs::integers::<u8>());
            let d = tc.draw(gs::integers::<u8>());
            (format!("127.{b}.{c}.{d}"), true)
        }
        2 => ("[::1]".to_owned(), true),
        3 => ("[::ffff:127.0.0.1]".to_owned(), false),
        4 => ("[::]".to_owned(), false),
        5 => ("[fe80::1]".to_owned(), false),
        6 => ("0.0.0.0".to_owned(), false),
        7 => {
            let first =
                tc.draw(gs::sampled_from(vec![10u8, 126, 128, 172, 192, 8]));
            let d = tc.draw(gs::integers::<u8>().min_value(1).max_value(254));
            (format!("{first}.0.0.{d}"), false)
        }
        8 => {
            let lookalike = tc.draw(gs::sampled_from(vec![
                "localhost.evil.com",
                "sub.localhost",
                "localhost.",
                "127.0.0.1.nip.io",
                "evil-localhost",
            ]));
            (lookalike.to_owned(), false)
        }
        _ => ("api.example.com".to_owned(), false),
    };
    let port = tc.draw(gs::optional(
        gs::integers::<u16>().min_value(80).max_value(65535),
    ));
    let authority = match port {
        Some(p) => format!("{host}:{p}"),
        None => host,
    };
    let placement = tc.draw(gs::integers::<u8>().min_value(0).max_value(3));
    let marker = json!({ "$secret": "tok", "prefix": "Bearer " });
    let mut spec = json!({
        "method": "POST",
        "url": format!("{scheme}://{authority}/hook"),
    });
    match placement {
        0 => {
            // Secret in header.
            spec["headers"] = json!({ "authorization": marker });
        }
        1 => {
            // Secret directly as body.
            spec["body"] = marker;
        }
        2 => {
            // Secret nested inside JSON body array/object.
            spec["body"] = json!({ "nested": [{ "auth": marker }] });
        }
        _ => {
            // No secret at all.
            spec["body"] = json!({ "ok": true });
        }
    }

    let req = Request::parse(&spec).expect("valid request spec");
    let has_secret = placement < 3;
    assert_eq!(req.uses_secrets(), has_secret);

    let mut secrets = BTreeMap::new();
    secrets.insert("tok".to_owned(), "super-secret-value-1234".to_owned());

    let ready = req.ready(&secrets);
    let should_allow = !has_secret || scheme == "https" || is_loopback;
    assert_eq!(
        ready.is_ok(),
        should_allow,
        "spec={spec:?}, is_loopback={is_loopback}, ready={ready:?}"
    );
}

/// Property: resolving a request referencing a missing secret always fails.
#[hegel::test(test_cases = 100)]
fn request_ready_fails_when_secret_is_missing(tc: TestCase) {
    let name: String = tc.draw(
        gs::text()
            .alphabet("abcdefghijklmnopqrstuvwxyz0123456789_-")
            .min_size(1)
            .max_size(16),
    );
    let in_body = tc.draw(gs::booleans());
    let mut spec = json!({
        "method": "POST",
        "url": "https://api.example.com/test",
    });
    if in_body {
        spec["body"] = json!({ "token": { "$secret": name } });
    } else {
        spec["headers"] = json!({ "x-token": { "$secret": name } });
    }
    let req = Request::parse(&spec).unwrap();
    let empty = BTreeMap::new();
    assert!(
        req.ready(&empty).is_err(),
        "missing secret `{name}` succeeded"
    );
}

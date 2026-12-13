//! Property tests (`hegel`) and local mock-server integration tests for
//! Google AI Ultra OAuth 2.0 + RFC 9449 DPoP (`heiko_ai::google`).

#![allow(
    clippy::disallowed_methods,
    reason = "integration tests are synchronous entry points (ADR 0028)"
)]

use std::{
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hegel::{TestCase, generators as gs};
use heiko_ai::google::{
    AccountId,
    CALLBACK_PATH,
    DpopKey,
    Endpoints,
    GoogleAuth,
    GoogleError,
    OAuthClientConfig,
    PLAN_SCOPE,
    RedirectUri,
    Revocation,
    SCOPES,
    Store,
    verify_proof,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::{io::AsyncWriteExt, net::TcpListener};
use url::Url;

use crate::common::{
    MockReply,
    PlainTcp,
    google_account_record,
    google_auth,
    google_mock_endpoints as mock_endpoints,
    read_http_request,
    spawn_mock_server,
};

fn fake_id_token(claims: &Value) -> String {
    let header = URL_SAFE_NO_PAD.encode(b"{\"alg\":\"RS256\",\"typ\":\"JWT\"}");
    let payload = URL_SAFE_NO_PAD.encode(claims.to_string().as_bytes());
    format!("{header}.{payload}.sig")
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

fn extract_query_param(url: &str, name: &str) -> Option<String> {
    let parsed = Url::parse(url).unwrap();
    parsed
        .query_pairs()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
}

// ---------------------------------------------------------------------------
// Property tests (hegel)
// ---------------------------------------------------------------------------

#[hegel::test(test_cases = 60)]
fn dpop_proofs_always_verify_with_embedded_jwk(tc: TestCase) {
    let htm = tc.draw(gs::sampled_from(vec![
        "POST".to_owned(),
        "GET".to_owned(),
        "PUT".to_owned(),
    ]));
    let htu = tc.draw(gs::sampled_from(vec![
        "https://oauth2.googleapis.com/token".to_owned(),
        "http://127.0.0.1:8787/token".to_owned(),
        "https://example.test/oauth/token".to_owned(),
    ]));
    let jti = tc.draw(gs::text().min_size(1).max_size(48));
    let iat =
        tc.draw(gs::integers::<i64>().min_value(0).max_value(4_000_000_000));
    let nonce = tc.draw(gs::optional(gs::text().min_size(1).max_size(48)));

    let key = DpopKey::generate().unwrap();
    let reloaded = DpopKey::from_pkcs8_b64(&key.to_pkcs8_b64()).unwrap();
    assert_eq!(key.public_jwk().unwrap(), reloaded.public_jwk().unwrap());

    let jwt = reloaded
        .proof(&htm, &htu, &jti, iat, nonce.as_deref())
        .unwrap();
    let verified = verify_proof(&jwt).unwrap();
    assert_eq!(verified.jwk, key.public_jwk().unwrap());
    assert_eq!(verified.htm, htm);
    assert_eq!(verified.htu, htu);
    assert_eq!(verified.jti, jti);
    assert_eq!(verified.iat, iat);
    assert_eq!(verified.nonce, nonce);
}

#[hegel::test(test_cases = 100)]
fn account_id_is_always_filesystem_safe_and_roundtrips_parse(tc: TestCase) {
    let subject = tc.draw(gs::text().max_size(120));
    let id = AccountId::from_subject(&subject);
    assert_eq!(AccountId::from_subject(&subject), id, "deterministic");
    assert_eq!(AccountId::parse(id.as_str()), Some(id.clone()));
    assert!(!id.as_str().contains('/'));
    assert!(!id.as_str().contains('\\'));
    assert!(!id.as_str().contains('.'));
}

#[hegel::test(test_cases = 60)]
fn callback_validation_accepts_matching_state_and_rejects_mismatched(
    tc: TestCase,
) {
    let code = tc.draw(gs::sampled_from(vec![
        "4/0A-code_1".to_owned(),
        "abc123XYZ".to_owned(),
        "code-with-dashes".to_owned(),
    ]));
    let bad_state = tc.draw(gs::sampled_from(vec![
        "wrong-state".to_owned(),
        "".to_owned(),
        "other-123".to_owned(),
    ]));
    let as_full_url = tc.draw(gs::booleans());

    let dir = tempfile::tempdir().unwrap();
    let auth = GoogleAuth::with_endpoints(
        Store::at(dir.path()),
        OAuthClientConfig::new("client-id", "client-secret"),
        Endpoints::default(),
        PlainTcp,
    );
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let sign_in = rt.block_on(auth.start_sign_in(
        RedirectUri::new(8787, CALLBACK_PATH),
        None,
        false,
    ));
    let state = extract_query_param(sign_in.url(), "state").unwrap();

    let mut ok_url =
        Url::parse("http://127.0.0.1:8787/oauth2callback").unwrap();
    ok_url
        .query_pairs_mut()
        .append_pair("code", &code)
        .append_pair("state", &state);
    let ok_input = if as_full_url {
        ok_url.to_string()
    } else {
        format!("{}?{}", ok_url.path(), ok_url.query().unwrap())
    };
    let cb = sign_in.callback(&ok_input).unwrap();
    assert_eq!(cb.code, code);

    let mut bad_url =
        Url::parse("http://127.0.0.1:8787/oauth2callback").unwrap();
    bad_url
        .query_pairs_mut()
        .append_pair("code", &code)
        .append_pair("state", &bad_state);
    assert!(matches!(
        sign_in.callback(bad_url.as_str()),
        Err(GoogleError::StateMismatch)
    ));
}

// ---------------------------------------------------------------------------
// Deterministic mock-server tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn full_sign_in_exchanges_code_with_dpop_and_persists_account() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_async(dir.path()).await.unwrap();
    let client = OAuthClientConfig::new("test-client-id", "test-client-secret");

    // Start sign-in first so we know the exact OIDC nonce for our mock id_token.
    let auth_preview = GoogleAuth::with_endpoints(
        store.clone(),
        client.clone(),
        Endpoints::default(),
        PlainTcp,
    );
    let sign_in = auth_preview
        .start_sign_in(
            RedirectUri::new(8787, CALLBACK_PATH),
            Some("me@example.com".into()),
            false,
        )
        .await;
    assert_eq!(
        extract_query_param(sign_in.url(), "prompt"),
        None,
        "ordinary sign-in omits prompt=consent"
    );
    let state = extract_query_param(sign_in.url(), "state").unwrap();
    let nonce = extract_query_param(sign_in.url(), "nonce").unwrap();

    let id_token = fake_id_token(&json!({
        "iss": "https://accounts.google.com",
        "aud": "test-client-id",
        "nonce": nonce,
        "exp": now_secs() + 3600,
        "sub": "google-sub-42",
        "email": "me@example.com",
    }));
    let (port, recorded) =
        spawn_mock_server(vec![MockReply::json_with_headers(
            200,
            vec![("DPoP-Nonce".into(), "exchange-nonce-ignored".into())],
            json!({
                "access_token": "ya29.access-1",
                "expires_in": 3600,
                "refresh_token": "1//refresh-1",
                "scope": SCOPES,
                "id_token": id_token,
            })
            .to_string(),
        )])
        .await;

    let auth = GoogleAuth::with_endpoints(
        store.clone(),
        client,
        mock_endpoints(port),
        PlainTcp,
    );
    let cb = sign_in
        .callback(&format!(
            "http://127.0.0.1:8787/oauth2callback?code=auth-code-99&state={state}"
        ))
        .unwrap();
    let signed_in = auth.finish_sign_in(&sign_in, &cb).await.unwrap();
    assert_eq!(signed_in.email.as_deref(), Some("me@example.com"));
    assert_eq!(signed_in.label, "me@example.com");
    assert_eq!(
        store.active_async().await.unwrap(),
        Some(signed_in.account.clone())
    );

    // Verify DPoP proof on the token exchange request.
    let reqs = recorded.lock().unwrap().clone();
    assert_eq!(reqs.len(), 1);
    let dpop_header = reqs[0].headers.get("dpop").expect("DPoP header sent");
    let proof = verify_proof(dpop_header).unwrap();
    let expected_jti = URL_SAFE_NO_PAD.encode(Sha256::digest(b"auth-code-99"));
    assert_eq!(proof.jti, expected_jti);
    assert_eq!(proof.htm, "POST");
    assert_eq!(proof.htu, format!("http://127.0.0.1:{port}/token"));
    assert_eq!(proof.nonce, None, "exchange proof carries no nonce");

    // Exchange nonce must not be persisted (refresh uses its own nonce).
    let saved = store
        .load_account(&signed_in.account)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.dpop.as_ref().unwrap().nonce, None);

    // Cached access token is returned without another network call.
    assert_eq!(
        auth.access_token(&signed_in.account).await.unwrap(),
        "ya29.access-1"
    );
}

#[tokio::test]
async fn short_grant_sets_reconsent_and_next_sign_in_prompts_consent() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_async(dir.path()).await.unwrap();
    let client = OAuthClientConfig::new("test-client-id", "test-client-secret");

    let (port, _recorded) = spawn_mock_server(vec![MockReply::json(
        200,
        json!({
            "access_token": "ya29.short",
            "expires_in": 3600,
            "refresh_token": "1//refresh-short",
            "scope": "openid email",
        })
        .to_string(),
    )])
    .await;

    let auth = GoogleAuth::with_endpoints(
        store.clone(),
        client,
        mock_endpoints(port),
        PlainTcp,
    );
    let attempt1 = auth
        .start_sign_in(RedirectUri::new(8787, CALLBACK_PATH), None, false)
        .await;
    assert_eq!(extract_query_param(attempt1.url(), "prompt"), None);
    let state = extract_query_param(attempt1.url(), "state").unwrap();
    let cb = attempt1
        .callback(&format!("/oauth2callback?code=c1&state={state}"))
        .unwrap();

    let err = auth.finish_sign_in(&attempt1, &cb).await.unwrap_err();
    assert!(matches!(err, GoogleError::ScopeMissing));
    assert!(store.needs_reconsent_async().await);

    // Next sign-in automatically asks for consent again.
    let attempt2 = auth
        .start_sign_in(RedirectUri::new(8787, CALLBACK_PATH), None, false)
        .await;
    assert_eq!(
        extract_query_param(attempt2.url(), "prompt").as_deref(),
        Some("consent")
    );
}

#[tokio::test]
async fn refresh_retries_once_on_use_dpop_nonce_and_persists_rotated_nonce() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_async(dir.path()).await.unwrap();
    let key = DpopKey::generate().unwrap();
    let record = google_account_record(
        "sub-refresh",
        Some("r@example.com"),
        "r@example.com",
        "ya29.old",
        "1//ref",
        0, // expired
        &key,
    );
    let id = record.id();
    store.save_account(&record).await.unwrap();

    let (port, recorded) = spawn_mock_server(vec![
        MockReply::json_with_headers(
            400,
            vec![("DPoP-Nonce".into(), "server-nonce-1".into())],
            json!({ "error": "use_dpop_nonce" }).to_string(),
        ),
        MockReply::json_with_headers(
            200,
            vec![("DPoP-Nonce".into(), "server-nonce-2".into())],
            json!({
                "access_token": "ya29.fresh",
                "expires_in": 3600,
                "scope": PLAN_SCOPE,
            })
            .to_string(),
        ),
    ])
    .await;

    let auth = google_auth(store.clone(), port);
    let token = auth.access_token(&id).await.unwrap();
    assert_eq!(token, "ya29.fresh");

    let reqs = recorded.lock().unwrap().clone();
    assert_eq!(reqs.len(), 2);
    let p1 = verify_proof(reqs[0].headers.get("dpop").unwrap()).unwrap();
    let p2 = verify_proof(reqs[1].headers.get("dpop").unwrap()).unwrap();
    assert_eq!(p1.nonce, None);
    assert_eq!(p2.nonce.as_deref(), Some("server-nonce-1"));
    assert_ne!(p1.jti, p2.jti, "retry uses a fresh jti");

    let saved = store.load_account(&id).await.unwrap().unwrap();
    assert_eq!(saved.dpop.unwrap().nonce.as_deref(), Some("server-nonce-2"));
}

#[tokio::test]
async fn refresh_retries_once_on_invalid_dpop_proof_using_server_date_header() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_async(dir.path()).await.unwrap();
    let key = DpopKey::generate().unwrap();
    let mut record = google_account_record(
        "sub-skew", None, "skew", "ya29.old", "1//ref", 0, &key,
    );
    record.dpop.as_mut().unwrap().nonce = Some("n1".into());
    let id = record.id();
    store.save_account(&record).await.unwrap();

    let skewed_time = SystemTime::now() + Duration::from_secs(600);
    let date_header = httpdate::fmt_http_date(skewed_time);
    let (port, recorded) = spawn_mock_server(vec![
        MockReply::json_with_headers(
            400,
            vec![("Date".into(), date_header)],
            json!({ "error": "invalid_dpop_proof" }).to_string(),
        ),
        MockReply::json(
            200,
            json!({
                "access_token": "ya29.skew-ok",
                "expires_in": 3600,
            })
            .to_string(),
        ),
    ])
    .await;

    let auth = google_auth(store, port);
    let refreshed = auth.refresh_account(&id).await.unwrap();
    assert_eq!(refreshed.tokens.unwrap().access_token, "ya29.skew-ok");

    let reqs = recorded.lock().unwrap().clone();
    assert_eq!(reqs.len(), 2);
    let p1 = verify_proof(reqs[0].headers.get("dpop").unwrap()).unwrap();
    let p2 = verify_proof(reqs[1].headers.get("dpop").unwrap()).unwrap();
    assert!(
        (p2.iat - p1.iat - 600).abs() <= 5,
        "retry iat should track server Date header (+600s), got delta {}",
        p2.iat - p1.iat
    );
}

#[tokio::test]
async fn sign_out_revokes_without_dpop_and_clears_local_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_async(dir.path()).await.unwrap();
    let key = DpopKey::generate().unwrap();
    let record = google_account_record(
        "sub-signout",
        Some("out@example.com"),
        "out@example.com",
        "ya29.active",
        "1//revoke-me",
        i64::MAX,
        &key,
    );
    let id = record.id();
    store.save_account(&record).await.unwrap();
    store.set_active_async(&id).await.unwrap();

    let (port, recorded) = spawn_mock_server(vec![MockReply::json(
        400,
        json!({ "error": "invalid_token" }).to_string(),
    )])
    .await;

    let auth = google_auth(store.clone(), port);
    let outcome = auth.sign_out(&id).await.unwrap();
    assert_eq!(outcome, Revocation::Revoked);

    let reqs = recorded.lock().unwrap().clone();
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].path, "/revoke");
    assert!(
        !reqs[0].headers.contains_key("dpop"),
        "revoke must not send a DPoP header"
    );
    assert!(reqs[0].body.contains("token=1%2F%2Frevoke-me"));

    let saved = store.load_account(&id).await.unwrap().unwrap();
    assert!(!saved.is_signed_in());
    assert_eq!(store.active_async().await.unwrap(), None);
}

/// A token endpoint that rotates the refresh token on every refresh and
/// refuses one already used, as Google's reuse detection does. Answers
/// `refreshes` requests, then stops.
async fn spawn_rotating_server(
    first: &str,
    scope: &'static str,
) -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let sent = Arc::new(Mutex::new(Vec::new()));
    let seen = sent.clone();
    let mut current = first.to_owned();
    tokio::spawn(async move {
        let mut n = 0;
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let req = read_http_request(&mut socket).await;
            let given = url::form_urlencoded::parse(req.body.as_bytes())
                .find(|(k, _)| k == "refresh_token")
                .map(|(_, v)| v.into_owned())
                .unwrap_or_default();
            seen.lock().unwrap().push(given.clone());
            let (status, body) = if given == current {
                n += 1;
                current = format!("1//rotated-{n}");
                (
                    200,
                    json!({
                        "access_token": format!("ya29.fresh-{n}"),
                        "refresh_token": current,
                        "expires_in": 3600,
                        "scope": scope,
                    }),
                )
            } else {
                (400, json!({ "error": "invalid_grant" }))
            };
            let body = body.to_string();
            let head = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(body.as_bytes()).await.unwrap();
            let _ = socket.shutdown().await;
        }
    });
    (port, sent)
}

async fn expired_account(store: &Store) -> heiko_ai::google::AccountId {
    let key = DpopKey::generate().unwrap();
    let record = google_account_record(
        "sub-rotate",
        None,
        "rotate",
        "ya29.old",
        "1//first",
        0,
        &key,
    );
    store.save_account(&record).await.unwrap();
    record.id()
}

/// Several runs on one account, each with its own `GoogleAuth`, ask
/// for an access token at once as it expires: one refresh goes to
/// Google, and every run gets its token, so Google's reuse detection
/// never sees a refresh token twice.
#[hegel::test(test_cases = 20)]
fn concurrent_refreshes_send_each_refresh_token_once(tc: TestCase) {
    let callers = tc.draw(gs::integers::<usize>().min_value(2).max_value(5));
    heiko_testing::block_on_io(async {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_async(dir.path()).await.unwrap();
        let id = expired_account(&store).await;
        let (port, sent) = spawn_rotating_server("1//first", PLAN_SCOPE).await;
        let tokens = futures_util::future::join_all((0..callers).map(|_| {
            let auth = google_auth(store.clone(), port);
            let id = id.clone();
            async move { auth.access_token(&id).await }
        }))
        .await;
        for token in &tokens {
            assert_eq!(
                token.as_deref().ok(),
                Some("ya29.fresh-1"),
                "{tokens:?}"
            );
        }
        assert_eq!(*sent.lock().unwrap(), ["1//first"], "one refresh");
    });
}

/// The case found: a refresh whose grant lacked the plan's scope
/// returned before saving, losing the refresh token Google rotated.
#[tokio::test]
async fn a_refresh_without_the_plan_scope_keeps_the_rotated_token() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_async(dir.path()).await.unwrap();
    let id = expired_account(&store).await;
    let (port, _) = spawn_rotating_server("1//first", "openid").await;
    let auth = google_auth(store.clone(), port);
    let refreshed = auth.access_token(&id).await;
    assert!(
        matches!(refreshed, Err(heiko_ai::google::GoogleError::ScopeMissing)),
        "{refreshed:?}"
    );
    let saved = store.load_account(&id).await.unwrap().unwrap();
    assert_eq!(saved.tokens.unwrap().refresh_token, "1//rotated-1");
}

#[tokio::test]
async fn store_save_account_leaves_no_temp_files_and_supports_sync_reads() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("google");
    let store = Store::at(&root);
    let key = DpopKey::generate().unwrap();
    let record = google_account_record(
        "sub-atomic",
        Some("atomic@example.com"),
        "atomic@example.com",
        "ya29.atomic",
        "1//atomic",
        i64::MAX,
        &key,
    );
    let id = record.id();

    store.save_account(&record).await.unwrap();
    store.set_active_async(&id).await.unwrap();

    // Sync active() and load() match async active_async() and load_account().
    assert_eq!(store.active().unwrap(), Some(id.clone()));
    assert_eq!(store.active_async().await.unwrap(), Some(id.clone()));
    assert_eq!(store.load(&id).unwrap().as_ref(), Some(&record));
    assert_eq!(
        store.load_account(&id).await.unwrap().as_ref(),
        Some(&record)
    );

    // No leaked `.accounts.*.tmp` in root or accounts directory, and 0700/0600 modes.
    for entry in std::fs::read_dir(&root).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        assert!(
            !name.ends_with(".tmp"),
            "leaked temp file in store root: {name}"
        );
    }
    let accounts_dir = root.join("accounts");
    assert_eq!(
        std::fs::metadata(&accounts_dir)
            .unwrap()
            .permissions()
            .mode()
            & 0o077,
        0
    );
    for entry in std::fs::read_dir(&accounts_dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        assert!(!name.ends_with(".tmp"), "leaked temp file: {name}");
        assert_eq!(
            entry.metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[hegel::test(test_cases = 60)]
fn google_store_sync_and_async_views_agree_with_no_leaked_temps(tc: TestCase) {
    use std::collections::BTreeMap;

    let ops = tc.draw(
        gs::vecs(gs::tuples!(
            gs::sampled_from(vec![
                "sub-alpha".to_owned(),
                "sub-beta".to_owned(),
                "sub-gamma".to_owned(),
            ]),
            gs::sampled_from(vec![0u8, 1, 2]),
        ))
        .min_size(1)
        .max_size(16),
    );
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("google");
    let store = Store::at(&root);
    let mut model: BTreeMap<AccountId, heiko_ai::google::AccountRecord> =
        BTreeMap::new();
    let mut active: Option<AccountId> = None;

    for (step_idx, (subject, op)) in ops.into_iter().enumerate() {
        let id = AccountId::from_subject(&subject);
        match op {
            0 => {
                let record = heiko_ai::google::AccountRecord {
                    subject: subject.clone(),
                    email: Some(format!("{subject}@example.com")),
                    label: format!("label-{step_idx}"),
                    client_id: "cid".into(),
                    tokens: None,
                    dpop: None,
                };
                rt.block_on(store.save_account(&record)).unwrap();
                model.insert(id, record);
            }
            1 => {
                rt.block_on(store.set_active_async(&id)).unwrap();
                active = Some(id);
            }
            _ => {
                rt.block_on(store.clear_active_async()).unwrap();
                active = None;
            }
        }
        assert_eq!(store.active().unwrap(), active);
        assert_eq!(rt.block_on(store.active_async()).unwrap(), active);
        for (saved_id, expected) in &model {
            assert_eq!(store.load(saved_id).unwrap().as_ref(), Some(expected));
            assert_eq!(
                rt.block_on(store.load_account(saved_id)).unwrap().as_ref(),
                Some(expected)
            );
        }
    }

    if root.is_dir() {
        for entry in std::fs::read_dir(&root).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            assert!(!name.ends_with(".tmp"), "leaked temp in root: {name}");
        }
    }
    if root.join("accounts").is_dir() {
        for entry in std::fs::read_dir(root.join("accounts")).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            assert!(!name.ends_with(".tmp"), "leaked temp in accounts: {name}");
        }
    }
}

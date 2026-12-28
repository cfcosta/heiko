//! Real SSE clients with test-only credentials and local endpoints.
//! Callers own the temporary directory for the duration of the exchange.

pub mod samples;

use std::path::Path;

use heiko_ai::{
    google::{
        AccountRecord,
        DpopBinding,
        DpopKey,
        Endpoints,
        Google,
        GoogleAuth,
        OAuthClientConfig,
        SCOPES,
        SavedAccount,
        Store,
        Tokens,
    },
    http::Dialer,
    openrouter::{self, OpenRouter, OpenRouterAuth},
};
use url::Url;

use crate::http::PlainTcp;

/// Mock Google OAuth/API endpoints pointing at `127.0.0.1:{port}`.
pub fn google_mock_endpoints(port: u16) -> Endpoints {
    Endpoints {
        auth_url: Url::parse("https://accounts.google.com/o/oauth2/v2/auth")
            .unwrap(),
        token_url: Url::parse(&format!("http://127.0.0.1:{port}/token"))
            .unwrap(),
        revoke_url: Url::parse(&format!("http://127.0.0.1:{port}/revoke"))
            .unwrap(),
        api_base_url: Url::parse(&format!("http://127.0.0.1:{port}/v1beta"))
            .unwrap(),
    }
}

/// Constructs a [`GoogleAuth`] wired to `127.0.0.1:{port}` over [`PlainTcp`].
pub fn google_auth(store: Store, port: u16) -> GoogleAuth<PlainTcp> {
    GoogleAuth::with_endpoints(
        store,
        OAuthClientConfig::new("cid", "csec"),
        google_mock_endpoints(port),
        PlainTcp,
    )
}

/// Builds a DPoP-bound Google [`AccountRecord`] for mock tests.
pub fn google_account_record(
    subject: &str,
    email: Option<&str>,
    label: &str,
    access_token: &str,
    refresh_token: &str,
    expires_at_ms: i64,
    key: &DpopKey,
) -> AccountRecord {
    AccountRecord {
        subject: subject.into(),
        email: email.map(str::to_owned),
        label: label.into(),
        client_id: "cid".into(),
        tokens: Some(Tokens {
            access_token: access_token.into(),
            refresh_token: refresh_token.into(),
            expires_at_ms,
            refresh_expires_at_ms: None,
            scope: SCOPES.into(),
        }),
        dpop: Some(DpopBinding {
            pkcs8_b64: key.to_pkcs8_b64(),
            nonce: None,
        }),
    }
}

/// Seed one local Google account, bypassing interactive login.
pub async fn google(dir: &Path, port: u16) -> Google<PlainTcp> {
    google_with_dialer(dir, google_mock_endpoints(port), PlainTcp).await
}

/// A signed-in test account using the caller's local HTTP configuration.
pub async fn google_with_dialer<D: Dialer>(
    dir: &Path,
    endpoints: Endpoints,
    dialer: D,
) -> Google<D> {
    let store = Store::open_async(dir).await.unwrap();
    let key = DpopKey::generate().unwrap();
    let record = google_account_record(
        "sub-1",
        Some("u@example.com"),
        "u@example.com",
        "ya29.valid-token",
        "1//ref",
        i64::MAX,
        &key,
    );
    let id = record.id();
    store.save(&record).await.unwrap();
    let auth = GoogleAuth::with_endpoints(
        store,
        OAuthClientConfig::new("cid", "csec"),
        endpoints,
        dialer,
    );
    Google::new(auth, id)
}

/// OpenRouter OAuth and inference endpoints bound to the test port.
pub fn openrouter_endpoints(port: u16) -> openrouter::Endpoints {
    let base = format!("http://127.0.0.1:{port}");
    openrouter::Endpoints {
        auth_url: Url::parse(&format!("{base}/auth")).unwrap(),
        exchange_url: Url::parse(&format!("{base}/api/v1/auth/keys")).unwrap(),
        key_info_url: Url::parse(&format!("{base}/api/v1/key")).unwrap(),
        api_base_url: Url::parse(&format!("{base}/api/v1")).unwrap(),
    }
}

/// Seed a test OpenRouter API key in a local store.
pub async fn openrouter(dir: &Path, port: u16) -> OpenRouter<PlainTcp> {
    openrouter_with_dialer(dir, openrouter_endpoints(port), PlainTcp).await
}

/// A local key with a configurable transport, including test TLS.
pub async fn openrouter_with_dialer<D: Dialer>(
    dir: &Path,
    endpoints: openrouter::Endpoints,
    dialer: D,
) -> OpenRouter<D> {
    let store = openrouter::Store::open_async(dir.join("openrouter"))
        .await
        .unwrap();
    let id = openrouter::AccountId::from_seed("u1");
    store
        .save(&openrouter::AccountRecord {
            id: id.clone(),
            label: "acct".into(),
            api_key: "sk-or-v1-test".into(),
            user_id: Some("u1".into()),
        })
        .await
        .unwrap();
    let auth = OpenRouterAuth::with_dialer(store, endpoints, dialer);
    OpenRouter::new(auth, id)
}

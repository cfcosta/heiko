//! OpenRouter OAuth 2.0 PKCE authentication, local account storage, and
//! OpenAI-compatible Responses API streaming client
//! (`POST https://openrouter.ai/api/v1/responses`).

pub mod responses;
pub mod store;

use std::io;

use serde::Deserialize;
use serde_json::{Value, json};
use thiserror::Error;
use url::Url;

pub use self::{
    responses::{
        OpenRouter,
        PLAN_MODELS,
        PlanModel,
        SseResponsesParser,
        build_request_body,
        classify_http_error,
    },
    store::{AccountId, AccountRecord, AccountStore, SavedAccount, Store},
};
pub use crate::oauth::Pkce;
use crate::{
    http::{self, Dialer, Request, Tls},
    oauth::{CallbackError, LoopbackListener, read_callback_pairs},
    refusal::Refusal,
};

/// OpenRouter OAuth PKCE browser authorization endpoint.
pub const AUTH_URL: &str = "https://openrouter.ai/auth";
/// OpenRouter OAuth PKCE code-to-API-key exchange endpoint.
pub const EXCHANGE_URL: &str = "https://openrouter.ai/api/v1/auth/keys";
/// OpenRouter key metadata endpoint (`GET /api/v1/key`).
pub const KEY_INFO_URL: &str = "https://openrouter.ai/api/v1/key";
/// OpenRouter Responses API base URL.
pub const API_BASE_URL: &str = "https://openrouter.ai/api/v1";
/// OpenRouter keys management page.
pub const KEYS_URL: &str = "https://openrouter.ai/settings/keys";
/// OpenRouter credits top-up page.
pub const CREDITS_URL: &str = "https://openrouter.ai/settings/credits";
/// Attribution `HTTP-Referer` sent on OpenRouter requests.
pub const APP_REFERER: &str = "https://github.com/cfcosta/tau-agent";
/// Attribution `X-Title` sent on OpenRouter requests.
pub const APP_TITLE: &str = "heiko";
/// Loopback callback path.
pub const CALLBACK_PATH: &str = "/oauth2callback";
/// Preferred loopback port (falls back to any free ephemeral port if busy).
pub const PREFERRED_PORT: u16 = 8788;

const SUCCESS_PAGE: &str =
    "OpenRouter is connected to heiko. You can close this tab.";

/// Overridable OpenRouter endpoints (defaults to production URLs; tests point
/// at a local mock server).
#[derive(Debug, Clone)]
pub struct Endpoints {
    pub auth_url: Url,
    pub exchange_url: Url,
    pub key_info_url: Url,
    pub api_base_url: Url,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            auth_url: Url::parse(AUTH_URL).expect("valid AUTH_URL"),
            exchange_url: Url::parse(EXCHANGE_URL).expect("valid EXCHANGE_URL"),
            key_info_url: Url::parse(KEY_INFO_URL).expect("valid KEY_INFO_URL"),
            api_base_url: Url::parse(API_BASE_URL).expect("valid API_BASE_URL"),
        }
    }
}

impl Endpoints {
    pub(crate) fn api_url(&self, suffix: &str) -> Result<Url, url::ParseError> {
        let base = self.api_base_url.as_str().trim_end_matches('/');
        Url::parse(&format!("{base}/{suffix}"))
    }
}

pub(crate) fn with_attribution(req: Request) -> Request {
    req.header("HTTP-Referer", APP_REFERER)
        .header("X-Title", APP_TITLE)
}

/// Errors returned by OpenRouter OAuth sign-in and account lookups.
#[derive(Debug, Error)]
pub enum AuthError {
    #[error("storage error: {0}")]
    Io(#[from] io::Error),
    #[error("invalid callback URL: {0}")]
    InvalidCallback(String),
    #[error("OpenRouter refused sign-in ({status}): {message}")]
    ExchangeRejected { status: u16, message: String },
    #[error("OpenRouter returned an invalid response: {0}")]
    InvalidResponse(String),
    #[error("OpenRouter account {0} is not signed in")]
    NotSignedIn(AccountId),
}

impl AuthError {
    pub fn to_refusal(&self) -> Option<Refusal> {
        match self {
            Self::NotSignedIn(_) => {
                Some(Refusal::sign_in_again(self.to_string()))
            }
            _ => None,
        }
    }
}

/// In-progress OAuth PKCE browser sign-in parameters.
#[derive(Debug, Clone)]
pub struct SignIn {
    pub url: Url,
    pub pkce: Pkce,
}

/// Loopback listener receiving OpenRouter's OAuth callback on `127.0.0.1`.
#[derive(Debug)]
pub struct Loopback {
    inner: LoopbackListener,
}

impl Loopback {
    pub async fn bind() -> io::Result<Self> {
        Ok(Self {
            inner: LoopbackListener::bind(PREFERRED_PORT).await?,
        })
    }

    pub async fn bind_port(port: u16) -> io::Result<Self> {
        Ok(Self {
            inner: LoopbackListener::bind_port(port).await?,
        })
    }

    pub fn port(&self) -> u16 {
        self.inner.port()
    }

    pub fn redirect_uri(&self) -> String {
        self.inner.redirect_uri(CALLBACK_PATH)
    }

    pub async fn wait_for_code(&self) -> io::Result<Result<String, AuthError>> {
        self.inner
            .wait_for_callback(CALLBACK_PATH, SUCCESS_PAGE, parse_callback)
            .await
    }
}

/// Extracts the `code` query parameter from either a full callback URL
/// (`http://127.0.0.1:8788/oauth2callback?code=...`) or a relative request
/// target (`/oauth2callback?code=...`).
pub fn parse_callback(input: &str) -> Result<String, AuthError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(AuthError::InvalidCallback("empty callback".into()));
    }
    let parsed = if trimmed.starts_with('/') {
        Url::parse(&format!("http://127.0.0.1{trimmed}"))
    } else {
        Url::parse(trimmed)
    }
    .map_err(|e| AuthError::InvalidCallback(e.to_string()))?;

    let pairs: Vec<(String, String)> =
        parsed.query_pairs().into_owned().collect();
    let checked =
        read_callback_pairs(&pairs, None).map_err(|err| match err {
            CallbackError::Denied { error, .. } if !error.trim().is_empty() => {
                AuthError::InvalidCallback(format!(
                    "OpenRouter returned error: {error}"
                ))
            }
            CallbackError::NoCode | CallbackError::Denied { .. } => {
                AuthError::InvalidCallback(
                    "callback URL did not contain a `code` parameter".into(),
                )
            }
            other => AuthError::InvalidCallback(other.to_string()),
        })?;
    if checked.code.trim().is_empty() {
        return Err(AuthError::InvalidCallback(
            "callback URL did not contain a `code` parameter".into(),
        ));
    }
    Ok(checked.code)
}

/// Result of completing OpenRouter OAuth sign-in.
#[derive(Debug, Clone)]
pub struct SignedIn {
    pub account: AccountRecord,
}

#[derive(Debug, Deserialize)]
struct ExchangeResponse {
    key: String,
    #[serde(default)]
    user_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct KeyInfoEnvelope {
    data: KeyInfoData,
}

#[derive(Debug, Deserialize)]
struct KeyInfoData {
    #[serde(default)]
    label: Option<String>,
}

/// One model entry returned by OpenRouter's `GET /api/v1/models`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRouterModelInfo {
    pub id: String,
    pub name: String,
    pub context_length: Option<u64>,
    pub max_completion_tokens: Option<u64>,
    pub supports_reasoning: bool,
}

/// Parses OpenRouter's `GET /api/v1/models` JSON body (`{"data": [...]}`).
pub fn parse_models_response(body: &Value) -> Vec<OpenRouterModelInfo> {
    body.get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|model| {
            let id = model.get("id")?.as_str()?.trim();
            if id.is_empty() {
                return None;
            }
            let name = model
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(id)
                .to_owned();
            let top_provider = model.get("top_provider");
            let context_length = model
                .get("context_length")
                .and_then(Value::as_u64)
                .filter(|&n| n > 0)
                .or_else(|| {
                    top_provider
                        .and_then(|tp| tp.get("context_length"))
                        .and_then(Value::as_u64)
                        .filter(|&n| n > 0)
                });
            let max_completion_tokens = top_provider
                .and_then(|tp| tp.get("max_completion_tokens"))
                .and_then(Value::as_u64)
                .filter(|&n| n > 0);
            let supports_reasoning = model
                .get("supported_parameters")
                .and_then(Value::as_array)
                .is_some_and(|params| {
                    params.iter().any(|p| {
                        matches!(
                            p.as_str(),
                            Some("reasoning" | "include_reasoning")
                        )
                    })
                });
            Some(OpenRouterModelInfo {
                id: id.to_owned(),
                name,
                context_length,
                max_completion_tokens,
                supports_reasoning,
            })
        })
        .collect()
}

/// OpenRouter OAuth PKCE authenticator and account store wrapper.
#[derive(Debug, Clone)]
pub struct OpenRouterAuth<D: Dialer = Tls> {
    store: Store,
    endpoints: Endpoints,
    pub(crate) dialer: D,
}

impl OpenRouterAuth<Tls> {
    pub fn new(store: Store) -> Self {
        Self::with_dialer(store, Endpoints::default(), Tls)
    }
}

impl<D: Dialer> OpenRouterAuth<D> {
    pub fn with_dialer(store: Store, endpoints: Endpoints, dialer: D) -> Self {
        Self {
            store,
            endpoints,
            dialer,
        }
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn endpoints(&self) -> &Endpoints {
        &self.endpoints
    }

    /// Builds the browser authorization URL with a fresh S256 PKCE pair.
    pub fn begin_sign_in(&self, redirect_uri: &str) -> SignIn {
        let pkce = Pkce::new();
        let mut url = self.endpoints.auth_url.clone();
        url.query_pairs_mut()
            .append_pair("callback_url", redirect_uri)
            .append_pair("code_challenge", &pkce.challenge)
            .append_pair("code_challenge_method", "S256");
        SignIn { url, pkce }
    }

    /// Exchanges an OpenRouter OAuth `code` + `pkce` verifier for a user-owned
    /// API key, fetches a human-readable label when available, and saves the
    /// account as active.
    pub async fn exchange(
        &self,
        code: &str,
        pkce: &Pkce,
    ) -> Result<SignedIn, AuthError> {
        let body = json!({
            "code": code,
            "code_verifier": pkce.verifier,
            "code_challenge_method": "S256",
        });
        let req = with_attribution(Request::post_json(
            self.endpoints.exchange_url.clone(),
            &body,
        ));
        let resp = http::send(&self.dialer, &req).await?;
        if !resp.is_success() {
            return Err(AuthError::ExchangeRejected {
                status: resp.status,
                message: resp.text(),
            });
        }
        let exchanged: ExchangeResponse = serde_json::from_slice(&resp.body)
            .map_err(|e| AuthError::InvalidResponse(e.to_string()))?;
        if exchanged.key.trim().is_empty() {
            return Err(AuthError::InvalidResponse(
                "exchange response contained an empty API key".into(),
            ));
        }
        let key_label = self.fetch_key_label(&exchanged.key).await;
        let seed = exchanged
            .user_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&exchanged.key);
        let id = AccountId::from_seed(seed);
        let label = key_label
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                exchanged.user_id.clone().filter(|s| !s.trim().is_empty())
            })
            .unwrap_or_else(|| "OpenRouter".into());
        let record = AccountRecord {
            id: id.clone(),
            label,
            api_key: exchanged.key,
            user_id: exchanged.user_id,
        };
        self.store.save(&record).await?;
        self.store.set_active(&id).await?;
        Ok(SignedIn { account: record })
    }

    async fn fetch_key_label(&self, api_key: &str) -> Option<String> {
        let req = with_attribution(
            Request::get(self.endpoints.key_info_url.clone()).bearer(api_key),
        );
        let resp = http::send(&self.dialer, &req).await.ok()?;
        if !resp.is_success() {
            return None;
        }
        serde_json::from_slice::<KeyInfoEnvelope>(&resp.body)
            .ok()
            .and_then(|env| env.data.label)
    }

    /// Reads the saved API key for `account`.
    pub async fn api_key(
        &self,
        account: &AccountId,
    ) -> Result<String, AuthError> {
        let record = self
            .store
            .load_async(account)
            .await?
            .filter(AccountRecord::is_signed_in)
            .ok_or_else(|| AuthError::NotSignedIn(account.clone()))?;
        Ok(record.api_key)
    }

    /// Lists models from OpenRouter's `GET /api/v1/models` endpoint using
    /// `account`'s saved API key.
    pub async fn models(
        &self,
        account: &AccountId,
    ) -> Result<Vec<OpenRouterModelInfo>, AuthError> {
        let key = self.api_key(account).await?;
        let url = self
            .endpoints
            .api_url("models")
            .map_err(|e| AuthError::InvalidResponse(e.to_string()))?;
        let req = with_attribution(Request::get(url).bearer(&key));
        let resp = http::send(&self.dialer, &req).await?;
        if !resp.is_success() {
            return Err(AuthError::ExchangeRejected {
                status: resp.status,
                message: resp.text(),
            });
        }
        let body: Value = serde_json::from_slice(&resp.body)
            .map_err(|e| AuthError::InvalidResponse(e.to_string()))?;
        Ok(parse_models_response(&body))
    }

    /// Removes `account` from the local store and updates the active account.
    pub async fn sign_out(&self, account: &AccountId) -> Result<(), AuthError> {
        self.store.remove(account).await?;
        let active = self.store.active_async().await?;
        if active.as_ref() == Some(account) {
            let next = self
                .store
                .accounts()
                .await?
                .into_iter()
                .find(AccountRecord::is_signed_in)
                .map(|r| r.id);
            match next {
                Some(next) => self.store.set_active(&next).await?,
                None => self.store.clear_active().await?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_models_response_extracts_metadata_and_reasoning_support() {
        let body = json!({
            "data": [
                {
                    "id": "anthropic/claude-opus-4.6",
                    "name": "Anthropic: Claude Opus 4.6",
                    "context_length": 1_000_000,
                    "top_provider": {
                        "context_length": 1_000_000,
                        "max_completion_tokens": 64_000
                    },
                    "supported_parameters": ["tools", "reasoning"]
                },
                {
                    "id": "qwen/qwen3-coder",
                    "name": "",
                    "top_provider": {
                        "context_length": 262_144
                    },
                    "supported_parameters": ["tools"]
                },
                {
                    "id": "   ",
                    "name": "Ignored empty id"
                }
            ]
        });
        let parsed = parse_models_response(&body);
        assert_eq!(
            parsed,
            vec![
                OpenRouterModelInfo {
                    id: "anthropic/claude-opus-4.6".into(),
                    name: "Anthropic: Claude Opus 4.6".into(),
                    context_length: Some(1_000_000),
                    max_completion_tokens: Some(64_000),
                    supports_reasoning: true,
                },
                OpenRouterModelInfo {
                    id: "qwen/qwen3-coder".into(),
                    name: "qwen/qwen3-coder".into(),
                    context_length: Some(262_144),
                    max_completion_tokens: None,
                    supports_reasoning: false,
                },
            ]
        );
    }
}

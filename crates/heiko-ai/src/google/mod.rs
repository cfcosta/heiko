//! Google AI Ultra plan OAuth 2.0 + RFC 9449 DPoP authentication and account
//! storage for the Gemini Interactions per-user-quota API
//! (`v1beta/interactions:createPerUserQuota`).

pub mod authorize;
pub mod dpop;
pub mod interactions;
pub mod store;

use std::{
    io,
    time::{SystemTime, UNIX_EPOCH},
};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use thiserror::Error;
use url::Url;

pub use self::{
    authorize::{
        AuthorizeParams,
        CALLBACK_PATH,
        Callback,
        Loopback,
        PREFERRED_PORT,
        Pkce,
        RedirectUri,
        SignIn,
    },
    dpop::{DpopKey, PublicJwk, VerifiedProof, verify_proof},
    interactions::{
        API_REVISION,
        Google,
        InteractionsParser,
        PLAN_MODELS,
        PlanModel,
        UPGRADE_URL,
        build_request_body,
        classify_http_error,
        thinking_level,
    },
    store::{AccountId, AccountRecord, DpopBinding, Store, Tokens},
};
use crate::{
    http::{self, Dialer, Request, Response, Tls},
    oauth::random_token,
    refusal::Refusal,
};

/// Google OAuth 2.0 authorization endpoint.
pub const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
/// Google OAuth 2.0 token endpoint (accepts RFC 9449 DPoP).
pub const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
/// Google OAuth 2.0 token revocation endpoint.
pub const REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";
/// Gemini API base URL.
pub const API_BASE_URL: &str =
    "https://generativelanguage.googleapis.com/v1beta";
/// OAuth scope for Google AI Ultra personal subscription quota.
pub const PLAN_SCOPE: &str =
    "https://www.googleapis.com/auth/generative-language.peruserquota";
/// Full OAuth scope string requested during sign-in.
pub const SCOPES: &str = "openid email https://www.googleapis.com/auth/generative-language.peruserquota";
/// Google Account Connections URL where users can manage/revoke app access.
pub const CONNECTIONS_URL: &str = "https://myaccount.google.com/connections";
/// Env var for an allowlisted Google OAuth Desktop app client ID.
pub const CLIENT_ID_ENV: &str = "HEIKO_GOOGLE_CLIENT_ID";
/// Env var for the corresponding Google OAuth Desktop app client secret.
pub const CLIENT_SECRET_ENV: &str = "HEIKO_GOOGLE_CLIENT_SECRET";

/// Refresh an access token proactively when less than 60 seconds remain.
const REFRESH_SKEW_MS: i64 = 60_000;
/// Allowed clock skew when validating `id_token` expiry (OIDC Core).
const ID_TOKEN_SKEW_MS: i64 = 60_000;

/// Desktop app OAuth 2.0 client credentials allowlisted for `PLAN_SCOPE`.
#[derive(Clone, PartialEq, Eq)]
pub struct OAuthClientConfig {
    pub client_id: String,
    pub client_secret: String,
}

impl std::fmt::Debug for OAuthClientConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthClientConfig")
            .field("client_id", &self.client_id)
            .finish_non_exhaustive()
    }
}

impl OAuthClientConfig {
    pub fn new(
        client_id: impl Into<String>,
        client_secret: impl Into<String>,
    ) -> Self {
        Self {
            client_id: client_id.into(),
            client_secret: client_secret.into(),
        }
    }

    /// Loads `HEIKO_GOOGLE_CLIENT_ID` and `HEIKO_GOOGLE_CLIENT_SECRET` from
    /// the process environment.
    pub fn from_env() -> Result<Self, GoogleError> {
        let id = std::env::var(CLIENT_ID_ENV)
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());
        let secret = std::env::var(CLIENT_SECRET_ENV)
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());
        match (id, secret) {
            (Some(client_id), Some(client_secret)) => Ok(Self {
                client_id,
                client_secret,
            }),
            _ => Err(GoogleError::MissingClientConfig),
        }
    }
}

/// Google OAuth & API endpoints (overridable for local mock-server tests).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoints {
    pub auth_url: Url,
    pub token_url: Url,
    pub revoke_url: Url,
    pub api_base_url: Url,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            auth_url: Url::parse(AUTH_URL).expect("valid auth URL"),
            token_url: Url::parse(TOKEN_URL).expect("valid token URL"),
            revoke_url: Url::parse(REVOKE_URL).expect("valid revoke URL"),
            api_base_url: Url::parse(API_BASE_URL).expect("valid API base URL"),
        }
    }
}

/// Result of completing a Google AI Ultra sign-in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedIn {
    pub account: AccountId,
    pub label: String,
    pub email: Option<String>,
}

/// Outcome of revoking a Google refresh token at sign-out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revocation {
    /// Google confirmed revocation (HTTP 200 or `invalid_token`).
    Revoked,
    /// Revocation request failed or returned an unexpected status; local
    /// tokens were still cleared.
    Unconfirmed { status: Option<u16> },
}

/// Errors from Google AI Ultra OAuth, DPoP, and credential storage.
#[derive(Debug, Error)]
pub enum GoogleError {
    #[error(
        "Google OAuth client credentials are not configured \
         (set {CLIENT_ID_ENV} and {CLIENT_SECRET_ENV})"
    )]
    MissingClientConfig,
    #[error("DPoP error: {0}")]
    Dpop(String),
    #[error("invalid OAuth callback: {0}")]
    InvalidCallback(String),
    #[error("OAuth state parameter did not match this sign-in")]
    StateMismatch,
    #[error("Google sign-in was denied ({error})")]
    AuthorizationDenied {
        error: String,
        description: Option<String>,
    },
    #[error(
        "Google sign-in finished without the Gemini plan permission; \
         sign in again and keep generative AI access checked"
    )]
    ScopeMissing,
    #[error("Google returned no refresh token for this sign-in")]
    MissingRefreshToken,
    #[error("Google returned an invalid ID token: {0}")]
    InvalidIdToken(String),
    #[error(
        "Google token endpoint rejected the grant (HTTP {status}): {detail}"
    )]
    TokenRejected { status: u16, detail: String },
    #[error("Google sign-in is no longer valid ({detail}); sign in again")]
    ReauthRequired { detail: String },
    #[error("Google account `{0}` is not signed in")]
    NotSignedIn(AccountId),
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

impl GoogleError {
    /// Converts auth errors that require user action into a provider-neutral
    /// [`Refusal`].
    pub fn to_refusal(&self) -> Option<Refusal> {
        match self {
            Self::ReauthRequired { detail } => Some(Refusal::sign_in_again(
                format!("Google rejected your saved sign-in ({detail})."),
            )),
            Self::ScopeMissing => {
                Some(Refusal::sign_in_again(self.to_string()))
            }
            Self::NotSignedIn(_) => Some(Refusal::sign_in_again(
                "No Google AI Ultra account is signed in.",
            )),
            _ => None,
        }
    }
}

/// Google AI Ultra OAuth client and account manager.
#[derive(Debug, Clone)]
pub struct GoogleAuth<D: Dialer = Tls> {
    store: Store,
    client: OAuthClientConfig,
    endpoints: Endpoints,
    dialer: D,
}

impl GoogleAuth<Tls> {
    pub fn new(store: Store, client: OAuthClientConfig) -> Self {
        Self::with_endpoints(store, client, Endpoints::default(), Tls)
    }
}

impl<D: Dialer> GoogleAuth<D> {
    pub fn with_endpoints(
        store: Store,
        client: OAuthClientConfig,
        endpoints: Endpoints,
        dialer: D,
    ) -> Self {
        Self {
            store,
            client,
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

    /// Starts a browser sign-in flow. Automatically adds `prompt=consent` if
    /// `force_consent` is true or the previous sign-in came back short.
    pub async fn start_sign_in(
        &self,
        redirect_uri: RedirectUri,
        login_hint: Option<String>,
        force_consent: bool,
    ) -> SignIn {
        let ask_consent =
            force_consent || self.store.needs_reconsent_async().await;
        let pkce = Pkce::new();
        let params = AuthorizeParams {
            client_id: self.client.client_id.clone(),
            redirect_uri,
            state: random_token::<24>(),
            nonce: random_token::<24>(),
            code_challenge: pkce.challenge.clone(),
            login_hint,
            ask_consent,
        };
        SignIn::new(&self.endpoints.auth_url, params, pkce)
    }

    /// Exchanges the validated authorization `callback` for DPoP-bound tokens,
    /// validates the OIDC `id_token`, saves the account record, and marks it
    /// active.
    pub async fn finish_sign_in(
        &self,
        attempt: &SignIn,
        callback: &Callback,
    ) -> Result<SignedIn, GoogleError> {
        let dpop_key = DpopKey::generate()?;
        let redirect_uri = attempt.redirect_uri.to_string();
        let form = [
            ("grant_type", "authorization_code"),
            ("code", callback.code.as_str()),
            ("code_verifier", attempt.pkce.verifier.as_str()),
            ("redirect_uri", redirect_uri.as_str()),
            ("client_id", self.client.client_id.as_str()),
            ("client_secret", self.client.client_secret.as_str()),
        ];
        // Exchange: jti is SHA-256 of the single-use code, no nonce, never retried.
        let jti =
            URL_SAFE_NO_PAD.encode(Sha256::digest(callback.code.as_bytes()));
        let response = self.post_token(&form, &dpop_key, &jti, None, 0).await?;
        let token = parse_token_response(&response, false)?;

        let scope = token.scope.unwrap_or_default();
        if !has_plan_scope(&scope) {
            let _ = self.store.set_reconsent_async(true).await;
            return Err(GoogleError::ScopeMissing);
        }
        let Some(refresh_token) = token.refresh_token else {
            let _ = self.store.set_reconsent_async(true).await;
            return Err(GoogleError::MissingRefreshToken);
        };

        let identity = validate_id_token(
            token.id_token.as_deref(),
            &self.client.client_id,
            &attempt.nonce,
            now_ms(),
        )?;
        let _ = self.store.set_reconsent_async(false).await;

        let account_id = AccountId::from_subject(&identity.subject);
        let existing_label =
            self.store.load_account(&account_id).await?.map(|r| r.label);
        let label = existing_label
            .filter(|l| !l.trim().is_empty())
            .or_else(|| identity.email.clone())
            .unwrap_or_else(|| identity.subject.clone());

        let now = now_ms();
        let record = AccountRecord {
            subject: identity.subject,
            email: identity.email.clone(),
            label: label.clone(),
            client_id: self.client.client_id.clone(),
            tokens: Some(Tokens {
                access_token: token.access_token,
                refresh_token,
                expires_at_ms: now
                    .saturating_add(token.expires_in.saturating_mul(1000)),
                refresh_expires_at_ms: token
                    .refresh_token_expires_in
                    .map(|secs| now.saturating_add(secs.saturating_mul(1000))),
                scope,
            }),
            // Sign-in and refresh use separate server nonces, so the exchange
            // nonce is not kept.
            dpop: Some(DpopBinding {
                pkcs8_b64: dpop_key.to_pkcs8_b64(),
                nonce: None,
            }),
        };
        self.store.save_account(&record).await?;
        self.store.set_active_async(&account_id).await?;
        Ok(SignedIn {
            account: account_id,
            label,
            email: identity.email,
        })
    }

    /// Returns a valid access token for `account`, refreshing via DPoP if it
    /// is expired or within 60 seconds of expiry.
    pub async fn access_token(
        &self,
        account: &AccountId,
    ) -> Result<String, GoogleError> {
        let record = self
            .store
            .load_account(account)
            .await?
            .ok_or_else(|| GoogleError::NotSignedIn(account.clone()))?;
        if let Some(tokens) = &record.tokens
            && tokens.expires_at_ms > now_ms().saturating_add(REFRESH_SKEW_MS)
        {
            return Ok(tokens.access_token.clone());
        }
        let _lock = self.store.lock(account).await?;
        // Another instance may have refreshed while this one waited.
        if let Some(record) = self.store.load_account(account).await?
            && let Some(tokens) = &record.tokens
            && tokens.expires_at_ms > now_ms().saturating_add(REFRESH_SKEW_MS)
        {
            return Ok(tokens.access_token.clone());
        }
        let refreshed = self.refresh_locked(account).await?;
        refreshed
            .tokens
            .map(|t| t.access_token)
            .ok_or_else(|| GoogleError::NotSignedIn(account.clone()))
    }

    /// Refreshes the DPoP-bound grant for `account`, retrying at most once on
    /// `use_dpop_nonce` or `invalid_dpop_proof` (clock skew).
    pub async fn refresh_account(
        &self,
        account: &AccountId,
    ) -> Result<AccountRecord, GoogleError> {
        let _lock = self.store.lock(account).await?;
        self.refresh_locked(account).await
    }

    /// [`Self::refresh_account`], with `account`'s lock held.
    async fn refresh_locked(
        &self,
        account: &AccountId,
    ) -> Result<AccountRecord, GoogleError> {
        let mut record = self
            .store
            .load_account(account)
            .await?
            .ok_or_else(|| GoogleError::NotSignedIn(account.clone()))?;
        let Some(existing_tokens) = record.tokens.clone() else {
            return Err(GoogleError::NotSignedIn(account.clone()));
        };
        let Some(dpop_binding) = record.dpop.clone() else {
            return Err(GoogleError::ReauthRequired {
                detail: "account is missing its DPoP device key".into(),
            });
        };
        let dpop_key = DpopKey::from_pkcs8_b64(&dpop_binding.pkcs8_b64)?;
        let form = [
            ("grant_type", "refresh_token"),
            ("refresh_token", existing_tokens.refresh_token.as_str()),
            ("client_id", self.client.client_id.as_str()),
            ("client_secret", self.client.client_secret.as_str()),
        ];

        let mut nonce = dpop_binding.nonce.clone();
        let jti = random_token::<24>();
        let mut response = self
            .post_token(&form, &dpop_key, &jti, nonce.as_deref(), 0)
            .await?;

        if response.status == 400 {
            let err_code = parse_error_code(&response);
            let retry_nonce = response
                .header("dpop-nonce")
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(ToOwned::to_owned);
            if err_code.as_deref() == Some("use_dpop_nonce")
                && let Some(new_nonce) = retry_nonce
            {
                nonce = Some(new_nonce);
                let retry_jti = random_token::<24>();
                response = self
                    .post_token(
                        &form,
                        &dpop_key,
                        &retry_jti,
                        nonce.as_deref(),
                        0,
                    )
                    .await?;
            } else if err_code.as_deref() == Some("invalid_dpop_proof")
                && let Some(date) = response.header("date")
                && let Ok(server_time) = httpdate::parse_http_date(date)
                && let Ok(server_dur) = server_time.duration_since(UNIX_EPOCH)
            {
                let server_secs = server_dur.as_secs() as i64;
                let skew_secs = server_secs - (now_ms() / 1000);
                let retry_jti = random_token::<24>();
                response = self
                    .post_token(
                        &form,
                        &dpop_key,
                        &retry_jti,
                        nonce.as_deref(),
                        skew_secs,
                    )
                    .await?;
            }
        }

        let rotated_nonce = response
            .header("dpop-nonce")
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(ToOwned::to_owned)
            .or(nonce);
        let token = parse_token_response(&response, true)?;
        let scope_missing = token
            .scope
            .as_deref()
            .is_some_and(|scope| !has_plan_scope(scope));

        // Saved even when the plan's scope is missing: Google may have
        // rotated the refresh token, and the old one no longer works.
        let now = now_ms();
        record.tokens = Some(Tokens {
            access_token: token.access_token,
            refresh_token: token
                .refresh_token
                .unwrap_or(existing_tokens.refresh_token),
            expires_at_ms: now
                .saturating_add(token.expires_in.saturating_mul(1000)),
            refresh_expires_at_ms: token
                .refresh_token_expires_in
                .map(|secs| now.saturating_add(secs.saturating_mul(1000)))
                .or(existing_tokens.refresh_expires_at_ms),
            scope: token.scope.unwrap_or(existing_tokens.scope),
        });
        record.dpop = Some(DpopBinding {
            pkcs8_b64: dpop_binding.pkcs8_b64,
            nonce: rotated_nonce,
        });
        self.store.save_account(&record).await?;
        if scope_missing {
            return Err(GoogleError::ScopeMissing);
        }
        Ok(record)
    }

    /// Signs `account` out: revokes its refresh token at Google (without a
    /// `DPoP` header) and clears its local tokens and device key.
    pub async fn sign_out(
        &self,
        account: &AccountId,
    ) -> Result<Revocation, GoogleError> {
        // Not while a refresh of it is under way, whose save would bring
        // its tokens back.
        let _lock = self.store.lock(account).await?;
        let Some(mut record) = self.store.load_account(account).await? else {
            return Ok(Revocation::Revoked);
        };
        let revocation = if let Some(tokens) = &record.tokens {
            let req = Request::post_form(
                self.endpoints.revoke_url.clone(),
                &[("token", tokens.refresh_token.as_str())],
            );
            match http::send(&self.dialer, &req).await {
                Ok(resp)
                    if resp.status == 200
                        || (resp.status == 400
                            && parse_error_code(&resp).as_deref()
                                == Some("invalid_token")) =>
                {
                    Revocation::Revoked
                }
                Ok(resp) => Revocation::Unconfirmed {
                    status: Some(resp.status),
                },
                Err(_) => Revocation::Unconfirmed { status: None },
            }
        } else {
            Revocation::Revoked
        };

        record.tokens = None;
        record.dpop = None;
        self.store.save_account(&record).await?;
        if self.store.active_async().await?.as_ref() == Some(account) {
            self.store.clear_active_async().await?;
        }
        Ok(revocation)
    }

    async fn post_token(
        &self,
        form: &[(&str, &str)],
        key: &DpopKey,
        jti: &str,
        nonce: Option<&str>,
        skew_secs: i64,
    ) -> Result<Response, GoogleError> {
        let iat = (now_ms() / 1000) + skew_secs;
        let proof = key.proof(
            "POST",
            self.endpoints.token_url.as_str(),
            jti,
            iat,
            nonce,
        )?;
        let req = Request::post_form(self.endpoints.token_url.clone(), form)
            .header("DPoP", &proof);
        Ok(http::send(&self.dialer, &req).await?)
    }
}

/// Whether an OAuth `scope` string includes [`PLAN_SCOPE`].
pub fn has_plan_scope(scope: &str) -> bool {
    scope.split_whitespace().any(|part| part == PLAN_SCOPE)
}

#[derive(Debug, Deserialize)]
struct TokenPayload {
    access_token: Option<String>,
    expires_in: Option<i64>,
    refresh_token: Option<String>,
    refresh_token_expires_in: Option<i64>,
    scope: Option<String>,
    id_token: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

struct ParsedToken {
    access_token: String,
    expires_in: i64,
    refresh_token: Option<String>,
    refresh_token_expires_in: Option<i64>,
    scope: Option<String>,
    id_token: Option<String>,
}

fn parse_error_code(response: &Response) -> Option<String> {
    serde_json::from_slice::<TokenPayload>(&response.body)
        .ok()
        .and_then(|p| p.error)
}

fn parse_token_response(
    response: &Response,
    refreshing: bool,
) -> Result<ParsedToken, GoogleError> {
    let payload: Option<TokenPayload> =
        serde_json::from_slice(&response.body).ok();
    if !response.is_success() {
        let error_code = payload.as_ref().and_then(|p| p.error.clone());
        let detail = payload
            .as_ref()
            .and_then(|p| {
                p.error_description.clone().or_else(|| p.error.clone())
            })
            .unwrap_or_else(|| format!("HTTP {}", response.status));
        if refreshing
            && matches!(
                error_code.as_deref(),
                Some("invalid_grant" | "invalid_scope" | "unauthorized_client")
            )
        {
            return Err(GoogleError::ReauthRequired { detail });
        }
        return Err(GoogleError::TokenRejected {
            status: response.status,
            detail,
        });
    }
    let payload = payload.ok_or_else(|| GoogleError::TokenRejected {
        status: response.status,
        detail: "malformed JSON token response".into(),
    })?;
    let access_token = payload
        .access_token
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| GoogleError::TokenRejected {
            status: response.status,
            detail: "missing access_token".into(),
        })?;
    let expires_in =
        payload.expires_in.filter(|&secs| secs > 0).ok_or_else(|| {
            GoogleError::TokenRejected {
                status: response.status,
                detail: "missing or non-positive expires_in".into(),
            }
        })?;
    Ok(ParsedToken {
        access_token,
        expires_in,
        refresh_token: payload.refresh_token.filter(|s| !s.trim().is_empty()),
        refresh_token_expires_in: payload
            .refresh_token_expires_in
            .filter(|&secs| secs > 0),
        scope: payload.scope.filter(|s| !s.trim().is_empty()),
        id_token: payload.id_token.filter(|s| !s.trim().is_empty()),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IdTokenIdentity {
    pub subject: String,
    pub email: Option<String>,
}

/// Validates Google OIDC `id_token` claims received directly from Google's
/// TLS token endpoint (OIDC Core §3.1.3.7).
pub(crate) fn validate_id_token(
    id_token: Option<&str>,
    expected_aud: &str,
    expected_nonce: &str,
    now_ms: i64,
) -> Result<IdTokenIdentity, GoogleError> {
    let token = id_token.ok_or_else(|| {
        GoogleError::InvalidIdToken("missing id_token".into())
    })?;
    let payload_b64 = token.split('.').nth(1).ok_or_else(|| {
        GoogleError::InvalidIdToken("malformed JWT structure".into())
    })?;
    let bytes = URL_SAFE_NO_PAD.decode(payload_b64).map_err(|e| {
        GoogleError::InvalidIdToken(format!("bad payload base64: {e}"))
    })?;
    let claims: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|e| GoogleError::InvalidIdToken(format!("bad JSON: {e}")))?;

    let iss = claims.get("iss").and_then(|v| v.as_str()).unwrap_or("");
    if iss != "https://accounts.google.com" && iss != "accounts.google.com" {
        return Err(GoogleError::InvalidIdToken(format!(
            "unexpected issuer `{iss}`"
        )));
    }
    let aud = claims.get("aud").and_then(|v| v.as_str()).unwrap_or("");
    if aud != expected_aud {
        return Err(GoogleError::InvalidIdToken("audience mismatch".into()));
    }
    let nonce = claims.get("nonce").and_then(|v| v.as_str()).unwrap_or("");
    if nonce != expected_nonce {
        return Err(GoogleError::InvalidIdToken("nonce mismatch".into()));
    }
    let exp = claims
        .get("exp")
        .and_then(|v| v.as_i64())
        .ok_or_else(|| GoogleError::InvalidIdToken("missing exp".into()))?;
    if exp.saturating_mul(1000) < now_ms.saturating_sub(ID_TOKEN_SKEW_MS) {
        return Err(GoogleError::InvalidIdToken("token is expired".into()));
    }
    let subject = claims
        .get("sub")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| GoogleError::InvalidIdToken("missing sub".into()))?
        .to_owned();
    let email = claims
        .get("email")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    Ok(IdTokenIdentity { subject, email })
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
